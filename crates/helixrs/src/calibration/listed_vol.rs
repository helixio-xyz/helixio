//! Fitting SVI and SSVI smiles to listed option chains.
//!
//! [`calibrate_listed_vols`] reads one [`OptionChain`] per expiry, sets aside
//! the quotes it cannot use, and fits the rest twice:
//!
//! - **Raw SVI**, each expiry on its own. The wings stay inside Lee's bound,
//!   but butterfly and calendar arbitrage are possible, and are reported.
//!   [`ListedVolSpec::butterfly_free`] rules out the first.
//! - **SSVI**, all expiries together (Gatheral and Jacquier, 2014):
//!   `w(k, θ) = θ/2·[1 + ρφk + √((φk + ρ)² + 1 − ρ²)]` with
//!   `φ(θ) = η·θ^−γ·(1 + θ)^(γ−1)`. The fit holds `η(1 + |ρ|) < 2`,
//!   `0 < γ < ½` and `θ` rising with expiry, which rule out both arbitrages.
//!
//! An SSVI smile is an SVI smile, so both fits are [`ListedVolSurface`]s and
//! can be compared quote by quote.
//!
//! Both minimise squared volatility errors by Levenberg-Marquardt over smooth
//! bijections that hold the bounds, from a fixed set of starts, so a fit is
//! repeatable. Each expiry carries the same total weight.
//!
//! Raw venue quotes, with a bid, an ask and no forward, go through
//! [`prepare_option_chain`](super::option_quotes::prepare_option_chain) first.

use std::fmt;

use jiff::Timestamp;

use crate::analytics::listed_vol::{arbitrage_columns, times};
use crate::core::convert::count_to_f64;
use crate::core::linear::{FIT_ITERATION_CAP, inverse, levenberg_marquardt};
use crate::core::scalar::Scalar;
use crate::core::solve::SolveTolerance;
use crate::market::frame::{Column, Records};
use crate::marketdata::fx_vol::DeltaConvention;
use crate::marketdata::listed_vol::{
    ArbitrageKind, ListedVolArbitrage, ListedVolError, ListedVolSlice, ListedVolSurface,
    OptionQuoteConvention, SviParameters, butterfly, years_between,
};
use crate::models::analytic::{OptionKind, black76, black76_implied_vol};
use crate::qad::{MultiDirectionForward, Real};

/// Strikes a raw SVI smile needs: one per parameter.
const SVI_PARAMETERS: usize = 5;

/// The best grid starts polished per smile.
const POLISHED: usize = 4;

/// The least weight of a quote, relative to its expiry's largest, so a wing
/// with no vega still holds its slope.
const WEIGHT_FLOOR: f64 = 1e-3;

/// Points each side of a centre on the grid that holds a density positive.
const GRID_REACH: i32 = 40;

/// A grid point of `g` above this is not searched around for a floor.
const DIP: f64 = 0.1;

/// How far above zero the penalty holds Gatheral's `g`, so the
/// answer rests just inside the bound.
const BUTTERFLY_ROOM: f64 = 1e-4;

/// How hard each round of a butterfly-free fit pushes a low density up.
const BUTTERFLY_PENALTIES: [f64; 3] = [0.1, 1.0, 10.0];

/// A number with its slopes against the solver's five unknowns.
type Five = MultiDirectionForward<f64, 5>;

/// One quote on an option chain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionQuote {
    /// The strike.
    pub strike: f64,
    /// Call or put.
    pub kind: OptionKind,
    /// The volatility or premium, as the chain's convention says.
    pub value: f64,
    /// How much the quote counts against the others at its expiry: 1 where all
    /// count the same.
    pub weight: f64,
}

/// One expiry's quotes and the market they were observed in.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionChain {
    /// The instant the options expire.
    pub expiry: Timestamp,
    /// When the quotes were observed.
    pub time: Timestamp,
    /// The underlying's forward price for the expiry.
    pub forward: f64,
    /// The discount factor from `time` to the payment.
    pub discount: f64,
    /// What the quotes state.
    pub quote_convention: OptionQuoteConvention,
    /// The quotes, in any order.
    pub quotes: Vec<OptionQuote>,
}

/// How the smiles are fitted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListedVolSpec {
    /// Weight each quote by its vega, and not equally.
    pub vega_weighted: bool,
    /// An expiry is accepted when its RMS volatility error is at most this
    /// fraction of its mean quoted volatility.
    pub accept: f64,
    /// Keep each raw SVI smile free of butterfly arbitrage, so its density is
    /// nowhere negative. A smile that is free already does not change; another
    /// fits the quotes a little less closely.
    pub butterfly_free: bool,
}

impl Default for ListedVolSpec {
    /// Vega weights, accepting an RMS error of 1% of the mean volatility.
    fn default() -> Self {
        Self {
            vega_weighted: true,
            accept: 0.01,
            butterfly_free: false,
        }
    }
}

/// A chain that cannot be fitted.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ListedVolFitError {
    /// The terms or market of a chain, or the surface they make, are refused.
    Surface(ListedVolError),
    /// The acceptance bound is not positive and finite.
    InvalidAccept {
        /// The value given.
        value: f64,
    },
    /// Too few usable strikes to fix a smile.
    TooFewQuotes {
        /// The expiry.
        expiry: Timestamp,
        /// Strikes left.
        usable: usize,
        /// The quotes set aside at this expiry.
        rejected: Vec<RejectedQuote>,
    },
    /// No start gave finite parameters.
    NoFit {
        /// The expiry, or `None` for the joint SSVI fit.
        expiry: Option<Timestamp>,
    },
}

impl fmt::Display for ListedVolFitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(e) => write!(f, "{e}"),
            Self::InvalidAccept { value } => {
                write!(f, "accept must be positive and finite, got {value}")
            }
            Self::TooFewQuotes {
                expiry,
                usable,
                rejected,
            } => {
                write!(
                    f,
                    "expiry {expiry} has {usable} usable strikes and SVI needs {SVI_PARAMETERS}"
                )?;
                for (i, quote) in rejected.iter().enumerate() {
                    let lead = if i == 0 { "; rejected " } else { ", " };
                    write!(f, "{lead}{} {}: {}", quote.strike, quote.kind, quote.reason)?;
                }
                Ok(())
            }
            Self::NoFit {
                expiry: Some(expiry),
            } => write!(f, "no SVI smile fits expiry {expiry}"),
            Self::NoFit { expiry: None } => write!(f, "no SSVI surface fits the chains"),
        }
    }
}

impl std::error::Error for ListedVolFitError {}

impl From<ListedVolError> for ListedVolFitError {
    fn from(e: ListedVolError) -> Self {
        Self::Surface(e)
    }
}

/// Why a quote was not fitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RejectionReason {
    /// The strike is not positive and finite.
    InvalidStrike,
    /// The volatility or premium is not positive and finite.
    InvalidValue,
    /// An earlier quote has the same strike and kind.
    Duplicate,
    /// No volatility up to 500% gives the premium: it is at or below intrinsic
    /// value, or too high.
    NoImpliedVol,
    /// In the money, where the out-of-the-money quote says more.
    InTheMoney,
    /// The weight is not positive and finite.
    InvalidWeight,
    /// No bid, ask or last price to read.
    NoPrice,
    /// The bid is zero, so the ask alone says little.
    NoBid,
    /// The ask is below the bid.
    Crossed,
    /// The spread is wider than the rules allow.
    WideSpread,
    /// The quote is older than the rules allow.
    Stale,
    /// The volume is below what the rules require.
    LowVolume,
}

impl fmt::Display for RejectionReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidStrike => "strike is not positive and finite",
            Self::InvalidValue => "value is not positive and finite",
            Self::Duplicate => "duplicate of an earlier quote",
            Self::NoImpliedVol => "no implied volatility",
            Self::InTheMoney => "in the money",
            Self::InvalidWeight => "weight is not positive and finite",
            Self::NoPrice => "no price",
            Self::NoBid => "no bid",
            Self::Crossed => "ask below bid",
            Self::WideSpread => "spread too wide",
            Self::Stale => "too old",
            Self::LowVolume => "too little volume",
        })
    }
}

/// A quote that was not fitted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RejectedQuote {
    /// The expiry it is on.
    pub expiry: Timestamp,
    /// The strike.
    pub strike: f64,
    /// Call or put.
    pub kind: OptionKind,
    /// The volatility or premium given.
    pub value: f64,
    /// Why.
    pub reason: RejectionReason,
}

/// A fitted quote and what each surface says instead. Volatilities are
/// decimals, premiums are discounted, and an error is model less market.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListedVolResidual {
    /// The expiry.
    pub expiry: Timestamp,
    /// The strike.
    pub strike: f64,
    /// Call or put.
    pub kind: OptionKind,
    /// The volatility quoted, or implied by the premium quoted.
    pub vol: f64,
    /// The SVI volatility less `vol`.
    pub svi_error: f64,
    /// The SSVI volatility less `vol`.
    pub ssvi_error: f64,
    /// The premium quoted, or implied by the volatility quoted.
    pub premium: f64,
    /// The SVI premium less `premium`.
    pub svi_premium_error: f64,
    /// The SSVI premium less `premium`.
    pub ssvi_premium_error: f64,
}

/// The parameters all expiries of an SSVI surface share.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SsviParameters {
    /// The tilt, in `(−1, 1)`.
    pub rho: f64,
    /// The size of the curvature.
    pub eta: f64,
    /// How fast the curvature falls with total variance, in `(0, ½)`. One
    /// expiry does not determine `eta` and `gamma` separately.
    pub gamma: f64,
}

/// How well one surface fits one expiry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmileFit {
    /// The root mean square volatility error, unweighted.
    pub rms_error: f64,
    /// The largest absolute volatility error.
    pub max_error: f64,
    /// Whether `rms_error` is within the spec's bound.
    pub accepted: bool,
}

/// An SVI and an SSVI surface fitted to the same quotes.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedVolFit {
    /// Raw SVI, each expiry on its own.
    pub svi: ListedVolSurface,
    /// SSVI, all expiries together, free of static arbitrage.
    pub ssvi: ListedVolSurface,
    /// The SSVI parameters the expiries share.
    pub ssvi_parameters: SsviParameters,
    /// The SVI fit of each expiry, in the surface's order.
    pub svi_fits: Vec<SmileFit>,
    /// The SSVI fit of each expiry, in the surface's order.
    pub ssvi_fits: Vec<SmileFit>,
    /// Every fitted quote, by expiry then strike.
    pub residuals: Vec<ListedVolResidual>,
    /// Every quote set aside.
    pub rejected: Vec<RejectedQuote>,
    /// Butterfly arbitrage between the fitted quotes themselves, which a
    /// smooth smile can hide.
    pub quote_arbitrage: Vec<ListedVolArbitrage>,
}

/// One expiry's usable quotes, by strike.
struct Smile<'a> {
    chain: &'a OptionChain,
    years: f64,
    points: Vec<Point>,
}

#[derive(Clone, Copy)]
struct Point {
    quote: OptionQuote,
    /// Log-moneyness.
    k: f64,
    vol: f64,
    /// Sums to one over the expiry.
    weight: f64,
}

/// Fits both surfaces to `chains`, one per expiry, of options on `underlying`
/// quoted in `quote`. Deltas are read under `delta_convention`.
///
/// # Errors
///
/// [`ListedVolFitError`] for a chain whose market is refused, an expiry with
/// fewer than five usable strikes, or a fit with no finite answer. A fit that
/// is merely poor is returned, not accepted.
pub fn calibrate_listed_vols(
    underlying: &str,
    quote: &str,
    delta_convention: DeltaConvention,
    chains: &[OptionChain],
    spec: &ListedVolSpec,
) -> Result<ListedVolFit, ListedVolFitError> {
    if !(spec.accept.is_finite() && spec.accept > 0.0) {
        return Err(ListedVolFitError::InvalidAccept { value: spec.accept });
    }
    // A placeholder smile has the surface check every chain's market first.
    let slice = |chain: &OptionChain, svi| ListedVolSlice {
        expiry: chain.expiry,
        time: chain.time,
        forward: chain.forward,
        discount: chain.discount,
        quote_convention: chain.quote_convention,
        svi,
    };
    let surface = |slices| ListedVolSurface::new(underlying, quote, delta_convention, slices);
    let flat = SviParameters::new(1.0, 0.0, 0.0, 0.0, 1.0)?;
    let time = surface(chains.iter().map(|c| slice(c, flat)).collect())?.time();

    let mut sorted: Vec<&OptionChain> = chains.iter().collect();
    sorted.sort_by_key(|c| c.expiry);
    let mut rejected = Vec::new();
    let mut smiles = Vec::with_capacity(sorted.len());
    for chain in sorted {
        let (smile, refused) = Smile::read(chain, spec);
        if smile.points.len() < SVI_PARAMETERS {
            return Err(ListedVolFitError::TooFewQuotes {
                expiry: chain.expiry,
                usable: smile.points.len(),
                rejected: refused,
            });
        }
        rejected.extend(refused);
        smiles.push(smile);
    }

    let mut raw = smiles
        .iter()
        .map(|smile| {
            smile.fit_svi().ok_or(ListedVolFitError::NoFit {
                expiry: Some(smile.chain.expiry),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (ssvi_parameters, joint) =
        fit_ssvi(&smiles, &raw, time).ok_or(ListedVolFitError::NoFit { expiry: None })?;
    if spec.butterfly_free {
        for ((smile, svi), sound) in smiles.iter().zip(&mut raw).zip(&joint) {
            *svi = smile.without_butterfly(*svi, *sound);
        }
    }
    let build = |svis: &[SviParameters]| {
        surface(
            smiles
                .iter()
                .zip(svis)
                .map(|(smile, &svi)| slice(smile.chain, svi))
                .collect(),
        )
    };
    let mut residuals = Vec::new();
    for ((smile, svi), ssvi) in smiles.iter().zip(&raw).zip(&joint) {
        residuals.extend(smile.points.iter().map(|p| smile.residual(p, svi, ssvi)));
    }
    Ok(ListedVolFit {
        svi: build(&raw)?,
        ssvi: build(&joint)?,
        ssvi_parameters,
        svi_fits: smiles
            .iter()
            .zip(&raw)
            .map(|(s, svi)| s.quality(svi, spec))
            .collect(),
        ssvi_fits: smiles
            .iter()
            .zip(&joint)
            .map(|(s, svi)| s.quality(svi, spec))
            .collect(),
        residuals,
        rejected,
        quote_arbitrage: smiles.iter().filter_map(Smile::quote_butterfly).collect(),
    })
}

impl<'a> Smile<'a> {
    /// The quotes of `chain` a smile can be fitted to, and the rest.
    fn read(chain: &'a OptionChain, spec: &ListedVolSpec) -> (Self, Vec<RejectedQuote>) {
        let years = years_between(chain.time, chain.expiry);
        let mut rejected = Vec::new();
        let mut reject = |quote: &OptionQuote, reason| {
            rejected.push(RejectedQuote {
                expiry: chain.expiry,
                strike: quote.strike,
                kind: quote.kind,
                value: quote.value,
                reason,
            });
        };
        let positive = |x: f64| x.is_finite() && x > 0.0;
        let mut seen: Vec<(f64, OptionKind)> = Vec::new();
        let mut points: Vec<Point> = Vec::new();
        for quote in &chain.quotes {
            if !positive(quote.strike) {
                reject(quote, RejectionReason::InvalidStrike);
                continue;
            }
            if !positive(quote.value) {
                reject(quote, RejectionReason::InvalidValue);
                continue;
            }
            if !positive(quote.weight) {
                reject(quote, RejectionReason::InvalidWeight);
                continue;
            }
            if seen.contains(&(quote.strike, quote.kind)) {
                reject(quote, RejectionReason::Duplicate);
                continue;
            }
            seen.push((quote.strike, quote.kind));
            let vol = match chain.quote_convention {
                OptionQuoteConvention::Vol => Some(quote.value),
                OptionQuoteConvention::Premium => implied_vol(chain, quote, years),
            };
            let Some(vol) = vol else {
                reject(quote, RejectionReason::NoImpliedVol);
                continue;
            };
            points.push(Point {
                quote: *quote,
                k: (quote.strike / chain.forward).ln(),
                vol,
                weight: quote.weight,
            });
        }
        // Out of the money first at each strike, so the pair's other is dropped.
        let in_the_money = |p: &Point| p.quote.kind.sign() * p.k < 0.0;
        points.sort_by(|x, y| {
            x.quote
                .strike
                .total_cmp(&y.quote.strike)
                .then(in_the_money(x).cmp(&in_the_money(y)))
        });
        let mut kept: Vec<Point> = Vec::with_capacity(points.len());
        for point in points {
            if kept
                .last()
                .is_some_and(|p| p.quote.strike == point.quote.strike)
            {
                reject(&point.quote, RejectionReason::InTheMoney);
            } else {
                kept.push(point);
            }
        }
        if spec.vega_weighted {
            // Relative vega. The forward and √τ are common to the expiry.
            for p in &mut kept {
                let deviation = p.vol * years.sqrt();
                p.weight *= (0.5 * deviation - p.k / deviation).normal_density();
            }
            let most = kept.iter().fold(0.0_f64, |m, p| m.max(p.weight));
            for p in &mut kept {
                p.weight = p.weight.max(WEIGHT_FLOOR * most).max(f64::MIN_POSITIVE);
            }
        }
        let total: f64 = kept.iter().map(|p| p.weight).sum();
        for p in &mut kept {
            p.weight /= total;
        }
        let smile = Self {
            chain,
            years,
            points: kept,
        };
        (smile, rejected)
    }

    fn model_vol(&self, svi: &SviParameters, k: f64) -> f64 {
        (svi.total_variance(k) / self.years).sqrt()
    }

    fn residual(
        &self,
        point: &Point,
        svi: &SviParameters,
        ssvi: &SviParameters,
    ) -> ListedVolResidual {
        let OptionQuote {
            strike,
            kind,
            value,
            ..
        } = point.quote;
        let price = |vol: f64| {
            let undiscounted = black76(self.chain.forward, strike, vol, self.years, kind);
            self.chain.discount * undiscounted.unwrap_or(f64::NAN)
        };
        let premium = match self.chain.quote_convention {
            OptionQuoteConvention::Vol => price(point.vol),
            OptionQuoteConvention::Premium => value,
        };
        let (svi_vol, ssvi_vol) = (self.model_vol(svi, point.k), self.model_vol(ssvi, point.k));
        ListedVolResidual {
            expiry: self.chain.expiry,
            strike,
            kind,
            vol: point.vol,
            svi_error: svi_vol - point.vol,
            ssvi_error: ssvi_vol - point.vol,
            premium,
            svi_premium_error: price(svi_vol) - premium,
            ssvi_premium_error: price(ssvi_vol) - premium,
        }
    }

    fn quality(&self, svi: &SviParameters, spec: &ListedVolSpec) -> SmileFit {
        let count = count_to_f64(self.points.len());
        let (mut squares, mut max_error, mut level) = (0.0, 0.0_f64, 0.0);
        for p in &self.points {
            let error = self.model_vol(svi, p.k) - p.vol;
            squares += error * error;
            max_error = max_error.max(error.abs());
            level += p.vol;
        }
        let rms_error = (squares / count).sqrt();
        SmileFit {
            rms_error,
            max_error,
            accepted: rms_error <= spec.accept * level / count,
        }
    }

    /// The largest fall in the slope of undiscounted call prices between
    /// neighbouring quotes. A zero strike and a far strike close the ends:
    /// slopes run from at least −1 to at most zero.
    fn quote_butterfly(&self) -> Option<ListedVolArbitrage> {
        let forward = self.chain.forward;
        let mut before = (0.0, forward, -1.0);
        let mut worst: Option<(f64, f64)> = None;
        let mut note = |strike: f64, amount: f64| {
            // Slopes are of order one, so this is rounding.
            if amount < -1e-9 && worst.is_none_or(|(_, least)| amount < least) {
                worst = Some((strike, amount));
            }
        };
        for p in &self.points {
            let strike = p.quote.strike;
            let call =
                black76(forward, strike, p.vol, self.years, OptionKind::Call).unwrap_or(f64::NAN);
            let slope = (call - before.1) / (strike - before.0);
            note(before.0, slope - before.2);
            before = (strike, call, slope);
        }
        note(before.0, -before.2);
        worst.map(|(strike, amount)| ListedVolArbitrage {
            kind: ArbitrageKind::Butterfly,
            expiry: self.chain.expiry,
            earlier_expiry: None,
            strike,
            log_moneyness: (strike / forward).ln(),
            amount,
        })
    }

    /// The level of total variance and the width of log-moneyness that the
    /// solver's vector is scaled by.
    fn scales(&self) -> (f64, f64) {
        let width = self.points.iter().fold(0.0_f64, |m, p| m.max(p.k.abs()));
        let level = self
            .points
            .iter()
            .map(|p| p.weight * p.vol * p.vol * self.years)
            .sum::<f64>();
        (level, width)
    }

    /// Each quote's weighted volatility error, and its slope against the
    /// solver's vector.
    fn errors(&self, svi: &[Five; 5]) -> (Vec<f64>, Vec<[f64; 5]>) {
        self.points
            .iter()
            .map(|p| {
                let vol = (svi_variance(svi, p.k) / self.years).sqrt();
                let scale = p.weight.sqrt();
                (
                    scale * (vol.value() - p.vol),
                    vol.first_derivatives().map(|d| scale * d),
                )
            })
            .unzip()
    }

    /// The smile near `svi` that fits the quotes best with no butterfly
    /// arbitrage. `sound` is a smile that has none.
    ///
    /// Each round minimises the errors plus a penalty for a low density, then
    /// steps from the best smile that is free towards the answer, as far as
    /// smiles stay free. So the result is free whatever the penalty.
    fn without_butterfly(&self, svi: SviParameters, sound: SviParameters) -> SviParameters {
        if butterfly_sound(&svi) {
            return svi;
        }
        let (level, width) = self.scales();
        let error = |svi: &SviParameters| -> f64 {
            let miss = |p: &Point| self.model_vol(svi, p.k) - p.vol;
            self.points.iter().map(|p| p.weight * miss(p).powi(2)).sum()
        };
        let mut best = (error(&sound), sound);
        let mut advance = |target: [f64; 5]| {
            let from = natural_of(&best.1);
            let along = |share: f64| {
                from_natural(std::array::from_fn(|i| {
                    from[i] + share * (target[i] - from[i])
                }))
                .filter(butterfly_sound)
            };
            let (mut free, mut broken) = (0.0, 2.0);
            // The far end first.
            for _ in 0..16 {
                let share = f64::midpoint(free, broken);
                if let Some(found) = along(share) {
                    free = share;
                    let error = error(&found);
                    if error < best.0 {
                        best = (error, found);
                    }
                    if share == 1.0 {
                        break;
                    }
                } else {
                    broken = share;
                }
            }
            natural_of(&best.1)
        };
        let mut from = advance(natural_of(&svi));
        for penalty in BUTTERFLY_PENALTIES {
            let [least, left, right, m, sigma] = from;
            let start = [
                (least / level).ln(),
                logit(0.5 * left),
                logit(0.5 * right),
                m / width,
                (sigma / width).ln(),
            ];
            let wall = penalty * (level / self.years).sqrt();
            let mut found = None;
            minimise(&start, &mut found, |x| {
                let x = std::array::from_fn(|i| Five::variable(x[i], i));
                let svi = natural(x, level, width);
                let (mut residuals, mut jacobian) = self.errors(&svi);
                // The floors too, which the grid can step over. Always two, so
                // the solver sees as many residuals each time.
                let floors = from_natural(svi.map(|v| v.value()))
                    .map_or([0.0; 2], |s| butterfly_floors(&s).map(|(_, k)| k));
                let grid = butterfly_grid(svi[3].value(), svi[4].value())
                    .chain(butterfly_grid(0.0, level.sqrt()));
                for k in grid.chain(floors) {
                    let low = butterfly(k, svi_jet(&svi, k)) - BUTTERFLY_ROOM;
                    if low.value() < 0.0 {
                        residuals.push(wall * low.value());
                        jacobian.push(low.first_derivatives().map(|d| wall * d));
                    } else {
                        residuals.push(0.0);
                        jacobian.push([0.0; 5]);
                    }
                }
                (residuals, jacobian)
            });
            if let Some((_, x)) = found {
                from = advance(natural([x[0], x[1], x[2], x[3], x[4]], level, width));
            }
        }
        best.1
    }

    /// The raw SVI smile closest to the quotes.
    fn fit_svi(&self) -> Option<SviParameters> {
        let (level, width) = self.scales();
        let mut starts: Vec<(f64, [f64; 5])> = Vec::new();
        for centre in [-0.8, -0.4, -0.1, 0.1, 0.4, 0.8] {
            for bend in [0.05, 0.15, 0.5, 1.5] {
                starts.extend(self.start(centre * width, bend * width, level, width));
            }
        }
        starts.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut best: Option<(f64, Vec<f64>)> = None;
        for (_, start) in starts.iter().take(POLISHED) {
            minimise(start, &mut best, |x| {
                let x = std::array::from_fn(|i| Five::variable(x[i], i));
                self.errors(&natural(x, level, width))
            });
        }
        let (_, x) = best?;
        from_natural(natural([x[0], x[1], x[2], x[3], x[4]], level, width))
    }

    /// With the centre and bend fixed, SVI is linear in its other parameters:
    /// `w = a + d·y + c·√(y² + 1)`. The least-squares answer, moved inside the
    /// bounds, and its squared error.
    fn start(&self, m: f64, sigma: f64, level: f64, width: f64) -> Option<(f64, [f64; 5])> {
        let mut normal = vec![vec![0.0; 3]; 3];
        let mut rhs = [0.0; 3];
        let basis = |p: &Point| {
            let y = (p.k - m) / sigma;
            [1.0, y, y.hypot(1.0)]
        };
        let target = |p: &Point| p.vol * p.vol * self.years / level;
        for p in &self.points {
            let row = basis(p);
            for i in 0..3 {
                rhs[i] += p.weight * row[i] * target(p);
                for j in 0..3 {
                    normal[i][j] += p.weight * row[i] * row[j];
                }
            }
        }
        let solved = inverse(&normal)?;
        let [_, tilt, bend]: [f64; 3] =
            std::array::from_fn(|i| solved[i].iter().zip(&rhs).map(|(x, y)| x * y).sum());
        // Slopes of the wings, inside (0, 2).
        let slope = |x: f64| (x * level / sigma).clamp(1e-6 * level / width, 1.9);
        let (left, right) = (slope(bend - tilt), slope(bend + tilt));
        let (tilt, bend) = (
            0.5 * (right - left) * sigma / level,
            f64::midpoint(left, right) * sigma / level,
        );
        let a: f64 = self
            .points
            .iter()
            .map(|p| {
                let [_, y, root] = basis(p);
                p.weight * (target(p) - tilt * y - bend * root)
            })
            .sum();
        let dip = (left * right).sqrt() * sigma / level;
        let least = (a + dip).max(0.01);
        let error = self
            .points
            .iter()
            .map(|p| {
                let [_, y, root] = basis(p);
                let miss = least - dip + tilt * y + bend * root - target(p);
                p.weight * miss * miss
            })
            .sum();
        let start = [
            least.ln(),
            logit(0.5 * left),
            logit(0.5 * right),
            m / width,
            (sigma / width).ln(),
        ];
        Some((error, start))
    }
}

/// The volatility a premium implies, or `None` where none does.
fn implied_vol(chain: &OptionChain, quote: &OptionQuote, years: f64) -> Option<f64> {
    let undiscounted = quote.value / chain.discount;
    let intrinsic = (quote.kind.sign() * (chain.forward - quote.strike)).max(0.0);
    if undiscounted <= intrinsic {
        return None;
    }
    let vol = black76_implied_vol(undiscounted, chain.forward, quote.strike, years, quote.kind)?;
    // The solver can stop on its bracket: keep only what reprices.
    let back: f64 = black76(chain.forward, quote.strike, vol, years, quote.kind).ok()?;
    ((back - undiscounted).abs() <= 1e-8 * undiscounted.max(1.0) && vol > 1e-6).then_some(vol)
}

fn logit(x: f64) -> f64 {
    (x / (1.0 - x)).ln()
}

/// `(0, 1)` from any number.
fn logistic<R: Scalar>(x: R) -> R {
    R::multiplicative_identity() / ((-x).exponential() + 1.0)
}

/// The tilt of two positive wing slopes, kept inside `(−1, 1)`.
fn tilt(left: f64, right: f64) -> f64 {
    ((right - left) / (right + left)).clamp(-1.0 + 1e-12, 1.0 - 1e-12)
}

/// `[least variance, left slope, right slope, centre, bend]` from the
/// unconstrained vector: the bounds hold wherever the solver steps.
fn natural<R: Scalar>(x: [R; 5], level: f64, width: f64) -> [R; 5] {
    [
        x[0].exponential() * level,
        logistic(x[1]) * 2.0,
        logistic(x[2]) * 2.0,
        x[3] * width,
        x[4].exponential() * width,
    ]
}

/// The smile [`natural`] parameters describe.
fn from_natural([least, left, right, m, sigma]: [f64; 5]) -> Option<SviParameters> {
    SviParameters::new(
        least - sigma * (left * right).sqrt(),
        f64::midpoint(left, right),
        tilt(left, right),
        m,
        sigma,
    )
    .ok()
}

/// The [`natural`] parameters of a smile.
fn natural_of(svi: &SviParameters) -> [f64; 5] {
    [
        svi.least_variance(),
        svi.b * (1.0 - svi.rho),
        svi.b * (1.0 + svi.rho),
        svi.m,
        svi.sigma,
    ]
}

/// Log-moneyness where a smile's density is checked: close together around a
/// `centre`, and spreading out to a hundred times `width`.
fn butterfly_grid(centre: f64, width: f64) -> impl Iterator<Item = f64> {
    (-GRID_REACH..=GRID_REACH).map(move |i| {
        // sinh(5.3) is 100.
        centre + width * (5.3 * f64::from(i) / f64::from(GRID_REACH)).sinh()
    })
}

/// The least value of Gatheral's `g` near a smile's bend and near the money,
/// and where each is. A dip between grid points is followed to its floor.
fn butterfly_floors(svi: &SviParameters) -> [(f64, f64); 2] {
    let g = |k: f64| svi.butterfly(k);
    let centres = [(svi.m, svi.sigma), (0.0, svi.total_variance(0.0).sqrt())];
    centres.map(|(centre, width)| {
        let grid: Vec<(f64, f64)> = butterfly_grid(centre, width).map(|k| (g(k), k)).collect();
        let mut least = (f64::INFINITY, centre);
        for three in grid.windows(3) {
            let [(x, low), (y, _), (z, high)] = [three[0], three[1], three[2]];
            if y > x || y > z || y > DIP {
                continue;
            }
            // Thirds, as `g` falls to one floor between neighbours.
            let (mut low, mut high) = (low, high);
            for _ in 0..40 {
                let third = (high - low) / 3.0;
                if g(low + third) < g(high - third) {
                    high -= third;
                } else {
                    low += third;
                }
            }
            let k = f64::midpoint(low, high);
            least = [(y, three[1].1), (g(k), k)]
                .into_iter()
                .fold(least, |m, p| if p.0 < m.0 { p } else { m });
        }
        // Far out `g` tends to a positive limit, so the ends need no search.
        [grid[0], grid[grid.len() - 1]]
            .into_iter()
            .fold(least, |m, p| if p.0 < m.0 { p } else { m })
    })
}

/// Whether a smile's density is nowhere negative.
fn butterfly_sound(svi: &SviParameters) -> bool {
    butterfly_floors(svi).iter().all(|(least, _)| *least >= 0.0)
}

/// Total variance from [`natural`] parameters, and its first two derivatives
/// in `k`.
fn svi_jet<R: Scalar>(svi: &[R; 5], k: f64) -> [R; 3] {
    let [_, left, right, m, sigma] = svi;
    let x = -(*m - k);
    let root = (x * x + *sigma * *sigma).sqrt();
    let b = (*left + *right) * 0.5;
    [
        svi_variance(svi, k),
        (*right - *left) * 0.5 + b * x / root,
        b * *sigma * *sigma / (root * root * root),
    ]
}

/// SVI total variance from [`natural`] parameters.
fn svi_variance<R: Scalar>([least, left, right, m, sigma]: &[R; 5], k: f64) -> R {
    let x = -(*m - k);
    *least - *sigma * (*left * *right).sqrt()
        + (*right - *left) * x * 0.5
        + (*left + *right) * (x * x + *sigma * *sigma).sqrt() * 0.5
}

/// Runs the solver from `start` and keeps the least error seen anywhere, so a
/// run stopped at its cap still counts.
fn minimise<Row: AsRef<[f64]>>(
    start: &[f64],
    best: &mut Option<(f64, Vec<f64>)>,
    evaluate: impl Fn(&[f64]) -> (Vec<f64>, Vec<Row>),
) {
    let tolerance = SolveTolerance {
        residual: 1e-13,
        step: 1e-13,
    };
    let tracked = |x: &[f64]| {
        let (residuals, jacobian) = evaluate(x);
        let error: f64 = residuals.iter().map(|r| r * r).sum();
        if error.is_finite() && best.as_ref().is_none_or(|(least, _)| error < *least) {
            *best = Some((error, x.to_vec()));
        }
        (residuals, jacobian)
    };
    // The outcome is read from `best`: quality is judged by the errors.
    let _ = levenberg_marquardt(start, tracked, tolerance, FIT_ITERATION_CAP);
}

/// SSVI total variance at log-moneyness `k`, from `[θ, η(1 − ρ), η(1 + ρ), γ]`.
fn ssvi_variance<R: Scalar>([theta, left, right, gamma]: [R; 4], k: f64) -> R {
    let eta = (left + right) * 0.5;
    let rho = (right - left) / (left + right);
    let x = curvature(theta, eta, gamma) * k;
    let shifted = x + rho;
    let root = (shifted * shifted - rho * rho + 1.0).sqrt();
    theta * (rho * x + root + 1.0) * 0.5
}

/// `φ(θ) = η·θ^−γ·(1 + θ)^(γ−1)`.
fn curvature<R: Scalar>(theta: R, eta: R, gamma: R) -> R {
    eta * ((gamma - 1.0) * (theta + 1.0).ln() - gamma * theta.ln()).exponential()
}

/// The SSVI surface closest to every quote, as of `time`: its shared parameters
/// and each expiry's smile, restated from the expiry's own observation.
fn fit_ssvi(
    smiles: &[Smile<'_>],
    raw: &[SviParameters],
    time: Timestamp,
) -> Option<(SsviParameters, Vec<SviParameters>)> {
    let years: Vec<f64> = smiles
        .iter()
        .map(|s| years_between(time, s.chain.expiry))
        .collect();
    // The at-the-money variances, made to rise, start the levels.
    let mut levels: Vec<f64> = Vec::with_capacity(raw.len());
    for ((svi, smile), t) in raw.iter().zip(smiles).zip(&years) {
        let variance = svi.total_variance(0.0) * t / smile.years;
        levels.push(match levels.last() {
            Some(&before) => variance.max(before * 1.001),
            None => variance,
        });
    }
    let steps = |i: usize| levels[i] - if i == 0 { 0.0 } else { levels[i - 1] };
    let shared = |x: &[f64]| {
        [
            2.0 * logistic(x[0]),
            2.0 * logistic(x[1]),
            0.5 * logistic(x[2]),
        ]
    };
    let evaluate = |x: &[f64]| {
        let [left, right, gamma] = shared(x);
        let slope = |value: f64, top: f64| value * (1.0 - value / top);
        let chain = [slope(left, 2.0), slope(right, 2.0), slope(gamma, 0.5)];
        let (mut residuals, mut jacobian) = (Vec::new(), Vec::new());
        let mut theta = 0.0;
        for (i, smile) in smiles.iter().enumerate() {
            theta += x[3 + i].exp();
            let lifted = [theta, left, right, gamma];
            let lifted =
                std::array::from_fn(|j| MultiDirectionForward::<f64, 4>::variable(lifted[j], j));
            for p in &smile.points {
                let vol = (ssvi_variance(lifted, p.k) / years[i]).sqrt();
                let scale = p.weight.sqrt();
                let by = vol.first_derivatives();
                let mut row = vec![0.0; x.len()];
                for j in 0..3 {
                    row[j] = scale * by[j + 1] * chain[j];
                }
                // Every step up to this expiry lifts its level.
                for j in 0..=i {
                    row[3 + j] = scale * by[0] * x[3 + j].exp();
                }
                residuals.push(scale * (vol.value() - p.vol));
                jacobian.push(row);
            }
        }
        (residuals, jacobian)
    };
    let mut best = None;
    for rho in [-0.5, 0.0, 0.5] {
        for eta in [0.3, 1.0] {
            for gamma in [0.2, 0.45] {
                let mut start = vec![
                    logit(0.5 * eta * (1.0 - rho)),
                    logit(0.5 * eta * (1.0 + rho)),
                    logit(2.0 * gamma),
                ];
                start.extend((0..smiles.len()).map(|i| steps(i).ln()));
                minimise(&start, &mut best, evaluate);
            }
        }
    }
    let (_, x) = best?;
    let [left, right, gamma] = shared(&x);
    let (eta, rho) = (f64::midpoint(left, right), tilt(left, right));
    let mut theta = 0.0;
    let fitted = smiles
        .iter()
        .enumerate()
        .map(|(i, smile)| {
            theta += x[3 + i].exp();
            let phi = curvature(theta, eta, gamma);
            let spread = 1.0 - rho * rho;
            SviParameters::new(
                0.5 * theta * spread,
                0.5 * theta * phi,
                rho,
                -rho / phi,
                spread.sqrt() / phi,
            )
            .ok()
            .map(|svi| svi.scaled(smile.years / years[i]))
        })
        .collect::<Option<Vec<_>>>()?;
    Some((SsviParameters { rho, eta, gamma }, fitted))
}

impl OptionChain {
    /// One row per quote, in the chain's order.
    #[must_use]
    pub fn records(&self) -> Records {
        let number =
            |read: fn(&OptionQuote) -> f64| Column::Number(self.quotes.iter().map(read).collect());
        Records::new(vec![
            ("strike", number(|q| q.strike)),
            (
                "kind",
                Column::Text(self.quotes.iter().map(|q| q.kind.to_string()).collect()),
            ),
            ("value", number(|q| q.value)),
            ("weight", number(|q| q.weight)),
        ])
    }
}

/// One row per quote set aside, and why.
pub(crate) fn rejected_table(rows: &[RejectedQuote]) -> Records {
    let number = |read: fn(&RejectedQuote) -> f64| Column::Number(rows.iter().map(read).collect());
    Records::new(vec![
        ("expiry", times(rows.iter().map(|r| Some(r.expiry)))),
        ("strike", number(|r| r.strike)),
        (
            "kind",
            Column::Text(rows.iter().map(|r| r.kind.to_string()).collect()),
        ),
        ("value", number(|r| r.value)),
        (
            "reason",
            Column::Text(rows.iter().map(|r| r.reason.to_string()).collect()),
        ),
    ])
}

impl ListedVolFit {
    /// One row per surface (`svi` or `ssvi`) and expiry: the market the smile
    /// keeps, its SVI parameters and its errors. Times are RFC 3339 text in
    /// UTC, and `accepted` reads `true` or `false`.
    #[must_use]
    pub fn parameters(&self) -> Records {
        let rows: Vec<(&str, &ListedVolSlice, &SmileFit)> = [
            ("svi", &self.svi, &self.svi_fits),
            ("ssvi", &self.ssvi, &self.ssvi_fits),
        ]
        .into_iter()
        .flat_map(|(name, surface, fits)| {
            let slices = surface.slices().iter();
            slices.zip(fits).map(move |(slice, fit)| (name, slice, fit))
        })
        .collect();
        let number = |read: fn(&ListedVolSlice) -> f64| {
            Column::Number(rows.iter().map(|(_, slice, _)| read(slice)).collect())
        };
        let error = |read: fn(&SmileFit) -> f64| {
            Column::Number(rows.iter().map(|(_, _, fit)| read(fit)).collect())
        };
        Records::new(vec![
            (
                "model",
                Column::Text(rows.iter().map(|(name, ..)| (*name).to_owned()).collect()),
            ),
            ("expiry", times(rows.iter().map(|(_, s, _)| Some(s.expiry)))),
            ("time", times(rows.iter().map(|(_, s, _)| Some(s.time)))),
            ("forward", number(|s| s.forward)),
            ("discount", number(|s| s.discount)),
            (
                "quote_convention",
                Column::Text(
                    rows.iter()
                        .map(|(_, s, _)| s.quote_convention.to_string())
                        .collect(),
                ),
            ),
            ("a", number(|s| s.svi.a)),
            ("b", number(|s| s.svi.b)),
            ("rho", number(|s| s.svi.rho)),
            ("m", number(|s| s.svi.m)),
            ("sigma", number(|s| s.svi.sigma)),
            ("rms_error", error(|f| f.rms_error)),
            ("max_error", error(|f| f.max_error)),
            (
                "accepted",
                Column::Text(rows.iter().map(|(.., f)| f.accepted.to_string()).collect()),
            ),
        ])
    }

    /// One row per fitted quote, as [`ListedVolResidual`].
    #[must_use]
    pub fn residual_records(&self) -> Records {
        let rows = &self.residuals;
        let number =
            |read: fn(&ListedVolResidual) -> f64| Column::Number(rows.iter().map(read).collect());
        Records::new(vec![
            ("expiry", times(rows.iter().map(|r| Some(r.expiry)))),
            ("strike", number(|r| r.strike)),
            (
                "kind",
                Column::Text(rows.iter().map(|r| r.kind.to_string()).collect()),
            ),
            ("vol", number(|r| r.vol)),
            ("svi_error", number(|r| r.svi_error)),
            ("ssvi_error", number(|r| r.ssvi_error)),
            ("premium", number(|r| r.premium)),
            ("svi_premium_error", number(|r| r.svi_premium_error)),
            ("ssvi_premium_error", number(|r| r.ssvi_premium_error)),
        ])
    }

    /// One row per quote set aside, and why.
    #[must_use]
    pub fn rejected_records(&self) -> Records {
        rejected_table(&self.rejected)
    }

    /// Every no-arbitrage condition that fails, with a `source` of `quotes`,
    /// `svi` or `ssvi`.
    #[must_use]
    pub fn arbitrage_records(&self) -> Records {
        let (mut sources, mut found) = (Vec::new(), Vec::new());
        for (source, rows) in [
            ("quotes", self.quote_arbitrage.clone()),
            ("svi", self.svi.arbitrage()),
            ("ssvi", self.ssvi.arbitrage()),
        ] {
            sources.extend(rows.iter().map(|_| source.to_owned()));
            found.extend(rows);
        }
        let mut columns = vec![("source", Column::Text(sources))];
        columns.extend(arbitrage_columns(&found));
        Records::new(columns)
    }
}
