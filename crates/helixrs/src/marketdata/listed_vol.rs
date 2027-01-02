//! A volatility surface for options that expire at an instant.
//!
//! A [`ListedVolSurface`] holds one raw SVI smile per expiry. Each
//! [`ListedVolSlice`] keeps the forward, discount factor, observation time and
//! quote convention it was built from. Years are 365 days, as on a
//! [`ListedOption`](crate::instruments::listed_option::ListedOption).
//!
//! # Coordinates
//!
//! A smile is total variance `w = σ²τ` in log-moneyness `k = ln(K/F)`:
//!
//! `w(k) = a + b·[ρ(k − m) + √((k − m)² + σ²)]`
//!
//! It is linear in `k` far from the money, and that is the wing extrapolation.
//!
//! # Between and beyond expiries
//!
//! The surface is read as of [`time`](ListedVolSurface::time), its latest
//! observation. At fixed `k`, total variance is linear in time between
//! expiries. Before the first and after the last, volatility at fixed `k` is
//! flat. Forwards are log-linear between expiries and flat beyond them. Zero
//! rates follow the variance rule.
//!
//! Interpolation this way adds no calendar arbitrage. It can add butterfly
//! arbitrage between two sound smiles, and so can carrying the last smile
//! further out, so [`arbitrage`](ListedVolSurface::arbitrage) speaks only for
//! the listed expiries.
//!
//! # Moving spot
//!
//! [`with_spot_shock`](ListedVolSurface::with_spot_shock) moves every forward
//! by one ratio. [`SmileDynamics`] says what the smile does. Both answers are
//! exact in SVI: `m` shifts, or nothing does.

use std::fmt;

use jiff::Timestamp;

use crate::core::convert::count_to_f64;
use crate::core::scalar::Scalar;
use crate::core::solve::{SolveTolerance, bisect_monotone};
use crate::core::vocabulary::impl_vocabulary;
use crate::marketdata::fx_vol::{DeltaConvention, DeltaQuote, delta};
use crate::models::analytic::OptionKind;

/// Seconds in the 365-day year that option time is measured in.
const YEAR_SECONDS: f64 = 365.0 * 86_400.0;

/// Points on the grid the arbitrage checks read.
const CHECK_POINTS: usize = 1_601;

/// Steps in the search for a delta's strike.
const DELTA_STEPS: usize = 2_000;

/// Years of 365 days from `from` to `to`.
pub(crate) fn years_between(from: Timestamp, to: Timestamp) -> f64 {
    to.duration_since(from).as_secs_f64() / YEAR_SECONDS
}

/// What an option quote states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OptionQuoteConvention {
    /// A lognormal volatility, a decimal per year of 365 days.
    Vol,
    /// A premium in the quote asset per unit of the underlying, paid now.
    Premium,
}

impl_vocabulary! {
    OptionQuoteConvention, "option quote convention";
    Vol     => "vol";
    Premium => "premium";
}

/// What a smile does when spot moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SmileDynamics {
    /// Each strike keeps its volatility.
    StickyStrike,
    /// Each delta keeps its volatility, so the smile moves with the forward.
    StickyDelta,
}

impl_vocabulary! {
    SmileDynamics, "smile dynamics";
    StickyStrike => "sticky_strike";
    StickyDelta  => "sticky_delta";
}

/// Which no-arbitrage condition fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArbitrageKind {
    /// One expiry's call prices are not convex in strike, so the implied
    /// density is negative.
    Butterfly,
    /// A wing's total variance grows faster than twice the log-moneyness,
    /// Lee's bound.
    Wing,
    /// Total variance falls from one expiry to the next.
    Calendar,
}

impl fmt::Display for ArbitrageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Butterfly => "butterfly",
            Self::Wing => "wing",
            Self::Calendar => "calendar",
        })
    }
}

/// One failed condition, at the point where it fails by most.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListedVolArbitrage {
    /// The condition.
    pub kind: ArbitrageKind,
    /// The expiry it fails at. For a calendar failure, the later one.
    pub expiry: Timestamp,
    /// The earlier expiry of a calendar failure.
    pub earlier_expiry: Option<Timestamp>,
    /// The strike, at `expiry`'s forward.
    pub strike: f64,
    /// `ln(strike / forward)`.
    pub log_moneyness: f64,
    /// How far it fails, always negative. For a smile's butterfly it is
    /// Gatheral's `g`, for quotes the drop in the call price's slope. For a
    /// wing it is two less the slope, and for a calendar failure the fall in
    /// total variance.
    pub amount: f64,
}

/// Raw SVI parameters of one expiry's total variance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SviParameters {
    /// The level.
    pub a: f64,
    /// The average wing slope.
    pub b: f64,
    /// The tilt, in `(−1, 1)`.
    pub rho: f64,
    /// The centre, in log-moneyness.
    pub m: f64,
    /// The width of the bend at the centre.
    pub sigma: f64,
}

impl SviParameters {
    /// Checked parameters. Arbitrage is reported by the surface and not
    /// refused here.
    ///
    /// # Errors
    ///
    /// [`ListedVolError::InvalidNumber`] unless `b ≥ 0`, `|rho| < 1`,
    /// `sigma > 0` and the least total variance is positive.
    pub fn new(a: f64, b: f64, rho: f64, m: f64, sigma: f64) -> Result<Self, ListedVolError> {
        let svi = Self {
            a,
            b,
            rho,
            m,
            sigma,
        };
        svi.check()?;
        Ok(svi)
    }

    fn check(&self) -> Result<(), ListedVolError> {
        let least = self.least_variance();
        for (input, value, valid) in [
            ("SVI a", self.a, true),
            ("SVI b", self.b, self.b >= 0.0),
            ("SVI rho", self.rho, self.rho.abs() < 1.0),
            ("SVI m", self.m, true),
            ("SVI sigma", self.sigma, self.sigma > 0.0),
            ("least SVI total variance", least, least > 0.0),
        ] {
            positive_finite(input, value, valid)?;
        }
        Ok(())
    }

    /// The smallest total variance on the smile.
    #[must_use]
    pub fn least_variance(&self) -> f64 {
        self.a + self.b * self.sigma * (1.0 - self.rho * self.rho).sqrt()
    }

    /// Total variance at log-moneyness `k`.
    #[must_use]
    pub fn total_variance(&self, k: f64) -> f64 {
        self.variance_in(k)
    }

    fn variance_in<R: Scalar>(&self, k: R) -> R {
        let x = k - self.m;
        (x * self.rho + (x * x + self.sigma * self.sigma).sqrt()) * self.b + self.a
    }

    /// Gatheral's `g(k)`: the implied density is negative where it is.
    #[must_use]
    pub fn butterfly(&self, k: f64) -> f64 {
        butterfly(k, self.variance_jet(k))
    }

    /// Total variance at `k` and its first two derivatives in `k`.
    pub(crate) fn variance_jet(&self, k: f64) -> [f64; 3] {
        let x = k - self.m;
        let root = x.hypot(self.sigma);
        [
            self.total_variance(k),
            self.b * (self.rho + x / root),
            self.b * self.sigma * self.sigma / (root * root * root),
        ]
    }

    /// The same smile with its total variance multiplied by `ratio`.
    pub(crate) fn scaled(self, ratio: f64) -> Self {
        Self {
            a: self.a * ratio,
            b: self.b * ratio,
            ..self
        }
    }

    /// How far from the money the checks read: past eight standard deviations
    /// and past the bend.
    fn reach(&self) -> f64 {
        (8.0 * self.total_variance(0.0).sqrt()).max(self.m.abs() + 5.0 * self.sigma)
    }
}

/// Gatheral's `g` at log-moneyness `k`, from total variance and its first two
/// derivatives there.
pub(crate) fn butterfly<R: Scalar>(k: f64, [w, slope, bend]: [R; 3]) -> R {
    let lead = -(slope * (0.5 * k) / w - 1.0);
    lead * lead - slope * slope * (R::multiplicative_identity() / w + 0.25) * 0.25 + bend * 0.5
}

/// One expiry's smile and the market it was read from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListedVolSlice {
    /// The instant the options expire.
    pub expiry: Timestamp,
    /// When the quotes were observed.
    pub time: Timestamp,
    /// The underlying's forward price for the expiry.
    pub forward: f64,
    /// The discount factor from `time` to the payment.
    pub discount: f64,
    /// What the quotes behind the smile stated.
    pub quote_convention: OptionQuoteConvention,
    /// Total variance from `time` to `expiry`.
    pub svi: SviParameters,
}

impl ListedVolSlice {
    fn years(&self) -> f64 {
        years_between(self.time, self.expiry)
    }
}

/// A surface that cannot be built or cannot answer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ListedVolError {
    /// The underlying or quote asset is blank.
    BlankName {
        /// The term left blank.
        term: &'static str,
    },
    /// The surface has no expiry.
    Empty,
    /// A number is out of its range or not finite.
    InvalidNumber {
        /// The input refused.
        input: &'static str,
        /// The value given.
        value: f64,
    },
    /// Two smiles share an expiry.
    DuplicateExpiry {
        /// The expiry.
        expiry: Timestamp,
    },
    /// An expiry is not after the time it is read at.
    Expired {
        /// The expiry.
        expiry: Timestamp,
        /// The time it is read at.
        at: Timestamp,
    },
    /// A value was asked for before the surface was observed.
    BeforeObservation {
        /// When the surface was observed.
        observed: Timestamp,
        /// The time asked for.
        at: Timestamp,
    },
    /// A spot delta needs the underlying's own discount factor, which the
    /// surface does not hold.
    SpotDelta {
        /// The convention refused.
        convention: DeltaConvention,
    },
    /// No strike has the delta.
    UnreachableDelta {
        /// The quote asked for.
        quote: DeltaQuote,
        /// The expiry.
        expiry: Timestamp,
    },
    /// The option is on another underlying or in another quote asset.
    WrongContract {
        /// The surface's `underlying/quote`.
        surface: String,
        /// The option's `underlying/quote`.
        option: String,
    },
}

impl fmt::Display for ListedVolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BlankName { term } => write!(f, "a surface's {term} must not be blank"),
            Self::Empty => write!(f, "a surface needs at least one expiry"),
            Self::InvalidNumber { input, value } => {
                write!(f, "a surface's {input} is not valid, got {value}")
            }
            Self::DuplicateExpiry { expiry } => write!(f, "expiry {expiry} is given twice"),
            Self::Expired { expiry, at } => {
                write!(f, "expiry {expiry} is not after {at}")
            }
            Self::BeforeObservation { observed, at } => write!(
                f,
                "the surface was observed at {observed} and cannot be read at {at}"
            ),
            Self::SpotDelta { convention } => write!(
                f,
                "a {convention} delta needs the underlying's own discount factor; use forward or \
                 forward_premium"
            ),
            Self::UnreachableDelta { quote, expiry } => {
                write!(f, "no strike is {quote} at {expiry}")
            }
            Self::WrongContract { surface, option } => {
                write!(
                    f,
                    "the surface is for {surface} and the option for {option}"
                )
            }
        }
    }
}

impl std::error::Error for ListedVolError {}

/// `Ok` when `valid` and finite.
pub(crate) fn positive_finite(
    input: &'static str,
    value: f64,
    valid: bool,
) -> Result<(), ListedVolError> {
    if valid && value.is_finite() {
        Ok(())
    } else {
        Err(ListedVolError::InvalidNumber { input, value })
    }
}

/// The volatility surface of one underlying's listed options.
#[derive(Clone, Debug, PartialEq)]
pub struct ListedVolSurface {
    underlying: String,
    quote: String,
    delta_convention: DeltaConvention,
    time: Timestamp,
    slices: Vec<ListedVolSlice>,
}

impl ListedVolSurface {
    /// A surface for `underlying` options quoted in `quote`, from one slice
    /// per expiry in any order. Deltas are read under `delta_convention`.
    ///
    /// # Errors
    ///
    /// [`ListedVolError`] for a blank name, no slices, a repeated expiry, an
    /// expiry not after the latest observation, a number out of range, or a
    /// spot delta convention.
    pub fn new(
        underlying: impl Into<String>,
        quote: impl Into<String>,
        delta_convention: DeltaConvention,
        mut slices: Vec<ListedVolSlice>,
    ) -> Result<Self, ListedVolError> {
        let (underlying, quote) = (underlying.into(), quote.into());
        for (term, name) in [("underlying", &underlying), ("quote", &quote)] {
            if name.trim().is_empty() {
                return Err(ListedVolError::BlankName { term });
            }
        }
        if delta_convention.is_spot() {
            return Err(ListedVolError::SpotDelta {
                convention: delta_convention,
            });
        }
        let Some(time) = slices.iter().map(|s| s.time).max() else {
            return Err(ListedVolError::Empty);
        };
        slices.sort_by_key(|s| s.expiry);
        for pair in slices.windows(2) {
            if pair[0].expiry == pair[1].expiry {
                return Err(ListedVolError::DuplicateExpiry {
                    expiry: pair[0].expiry,
                });
            }
        }
        for slice in &slices {
            if slice.expiry <= time {
                return Err(ListedVolError::Expired {
                    expiry: slice.expiry,
                    at: time,
                });
            }
            positive_finite("forward", slice.forward, slice.forward > 0.0)?;
            positive_finite("discount", slice.discount, slice.discount > 0.0)?;
            slice.svi.check()?;
        }
        Ok(Self {
            underlying,
            quote,
            delta_convention,
            time,
            slices,
        })
    }

    /// What the options are on.
    #[must_use]
    pub fn underlying(&self) -> &str {
        &self.underlying
    }

    /// The asset strikes and premiums are in.
    #[must_use]
    pub fn quote(&self) -> &str {
        &self.quote
    }

    /// The convention deltas are read under.
    #[must_use]
    pub fn delta_convention(&self) -> DeltaConvention {
        self.delta_convention
    }

    /// The latest observation, which the surface is read as of.
    #[must_use]
    pub fn time(&self) -> Timestamp {
        self.time
    }

    /// The smiles, earliest expiry first.
    #[must_use]
    pub fn slices(&self) -> &[ListedVolSlice] {
        &self.slices
    }

    /// The slices `expiry` reads, each with its weight on a quantity that
    /// accrues with time from [`time`](Self::time).
    fn accrual(
        &self,
        expiry: Timestamp,
    ) -> Result<impl Iterator<Item = (&ListedVolSlice, f64)>, ListedVolError> {
        if expiry <= self.time {
            return Err(ListedVolError::Expired {
                expiry,
                at: self.time,
            });
        }
        let years = |to| years_between(self.time, to);
        let after = self.slices.partition_point(|s| s.expiry < expiry);
        let last = self.slices.len() - 1;
        let picked = if after <= last && self.slices[after].expiry == expiry {
            // Listed, so read as it was given.
            [Some((&self.slices[after], 1.0)), None]
        } else if after == 0 || after > last {
            let slice = &self.slices[after.min(last)];
            [Some((slice, years(expiry) / years(slice.expiry))), None]
        } else {
            let (near, far) = (&self.slices[after - 1], &self.slices[after]);
            let share = years_between(near.expiry, expiry) / years_between(near.expiry, far.expiry);
            [Some((near, 1.0 - share)), Some((far, share))]
        };
        Ok(picked.into_iter().flatten())
    }

    /// What restates `slice`'s variance from its own time to the surface's.
    pub(crate) fn rolled(&self, slice: &ListedVolSlice) -> f64 {
        years_between(self.time, slice.expiry) / slice.years()
    }

    /// Years of 365 days from the surface's time to `expiry`.
    pub(crate) fn years_to(&self, expiry: Timestamp) -> f64 {
        years_between(self.time, expiry)
    }

    /// The smiles whose weighted sum is total variance from the surface's time
    /// to `expiry`. The second has no weight where one is enough.
    pub(crate) fn smiles_at(
        &self,
        expiry: Timestamp,
    ) -> Result<[(SviParameters, f64); 2], ListedVolError> {
        let mut read = self
            .accrual(expiry)?
            .map(|(slice, weight)| (slice.svi, self.rolled(slice) * weight));
        let near = read.next().ok_or(ListedVolError::Empty)?;
        Ok([near, read.next().unwrap_or((near.0, 0.0))])
    }

    /// The forward price for `expiry`.
    ///
    /// # Errors
    ///
    /// [`ListedVolError::Expired`] unless `expiry` is after the surface's time.
    pub fn forward(&self, expiry: Timestamp) -> Result<f64, ListedVolError> {
        let read: Vec<_> = self.accrual(expiry)?.collect();
        Ok(match read[..] {
            [(near, _), (far, share)] => near.forward * (far.forward / near.forward).powf(share),
            _ => read[0].0.forward,
        })
    }

    /// The continuously compounded zero rate to `expiry`.
    pub(crate) fn zero_rate(&self, expiry: Timestamp) -> Result<f64, ListedVolError> {
        let log: f64 = self
            .accrual(expiry)?
            .map(|(slice, weight)| -slice.discount.ln() * self.rolled(slice) * weight)
            .sum();
        Ok(log / years_between(self.time, expiry))
    }

    /// The discount factor from the surface's time to `expiry`.
    ///
    /// # Errors
    ///
    /// As [`forward`](Self::forward).
    pub fn discount(&self, expiry: Timestamp) -> Result<f64, ListedVolError> {
        Ok((-self.zero_rate(expiry)? * years_between(self.time, expiry)).exp())
    }

    /// Total variance from the surface's time to `expiry` at log-moneyness `k`.
    pub(crate) fn variance_in<R: Scalar>(
        &self,
        expiry: Timestamp,
        k: R,
    ) -> Result<R, ListedVolError> {
        let mut total = R::additive_identity();
        for (slice, weight) in self.accrual(expiry)? {
            total = total + slice.svi.variance_in(k) * (self.rolled(slice) * weight);
        }
        Ok(total)
    }

    /// The volatility at log-moneyness `k`, in the caller's scalar.
    pub(crate) fn vol_in<R: Scalar>(&self, expiry: Timestamp, k: R) -> Result<R, ListedVolError> {
        let years = years_between(self.time, expiry);
        Ok((self.variance_in(expiry, k)? / years).sqrt())
    }

    /// The lognormal volatility at `strike` for `expiry`, listed or not.
    ///
    /// # Errors
    ///
    /// [`ListedVolError`] for a strike that is not positive and finite, or an
    /// expiry not after the surface's time.
    pub fn vol(&self, strike: f64, expiry: Timestamp) -> Result<f64, ListedVolError> {
        positive_finite("strike", strike, strike > 0.0)?;
        self.vol_in(expiry, (strike / self.forward(expiry)?).ln())
    }

    /// The strike the market names `quote`, under the surface's delta
    /// convention at the surface's time. Where a premium-adjusted call delta
    /// has two strikes, the higher.
    ///
    /// # Errors
    ///
    /// [`ListedVolError`] for a delta outside `(0, 1)` or that no strike has,
    /// or an expiry not after the surface's time.
    pub fn strike_at(&self, quote: DeltaQuote, expiry: Timestamp) -> Result<f64, ListedVolError> {
        let forward = self.forward(expiry)?;
        let years = years_between(self.time, expiry);
        let deviation = self.variance_in(expiry, 0.0)?.sqrt();
        let variance = |k: f64| self.variance_in(expiry, k).unwrap_or(f64::NAN);
        let unreachable = || ListedVolError::UnreachableDelta { quote, expiry };
        let tolerance = SolveTolerance {
            residual: 0.0,
            step: 1e-15,
        };
        let k = match quote {
            DeltaQuote::Atm => {
                // Delta-neutral: d₁ = 0, or d₂ = 0 where the premium counts.
                let side = if self.delta_convention.is_premium_adjusted() {
                    -1.0
                } else {
                    1.0
                };
                let gap = |x: f64| x - 0.5 * variance(side * x);
                let mut far = deviation * deviation + deviation;
                while gap(far) <= 0.0 {
                    far *= 2.0;
                    if far > 1e3 {
                        return Err(unreachable());
                    }
                }
                side * bisect_monotone(gap, 0.0, far, 0.0, tolerance, 200)
                    .map_err(|_| unreachable())?
                    .value
            }
            DeltaQuote::Put(wanted) | DeltaQuote::Call(wanted) => {
                positive_finite("delta", wanted, wanted > 0.0 && wanted < 1.0)?;
                let kind = if quote.is_call() {
                    OptionKind::Call
                } else {
                    OptionKind::Put
                };
                // `x` runs out of the money.
                let size = |x: f64| {
                    let k = kind.sign() * x;
                    let vol = (variance(k) / years).sqrt();
                    let strike = forward * k.exp();
                    let convention = self.delta_convention;
                    delta(forward, strike, vol, years, 1.0, convention, kind).abs()
                };
                let mut far = 2.0 * deviation;
                while size(far) >= wanted {
                    far *= 1.5;
                    if far > 300.0 {
                        return Err(unreachable());
                    }
                }
                let mut near = -2.0 * deviation;
                while size(near) < wanted && near > -60.0 * deviation {
                    near *= 1.5;
                }
                // Inward from the far wing, so the first crossing is the
                // strike the market means.
                let step = (far - near) / count_to_f64(DELTA_STEPS);
                let inside = (1..=DELTA_STEPS)
                    .map(|i| far - step * count_to_f64(i))
                    .find(|&x| size(x) >= wanted)
                    .ok_or_else(unreachable)?;
                kind.sign()
                    * bisect_monotone(size, inside, inside + step, wanted, tolerance, 200)
                        .map_err(|_| unreachable())?
                        .value
            }
        };
        Ok(forward * k.exp())
    }

    /// The volatility at a delta, or at the delta-neutral straddle.
    ///
    /// # Errors
    ///
    /// As [`strike_at`](Self::strike_at).
    pub fn vol_at(&self, quote: DeltaQuote, expiry: Timestamp) -> Result<f64, ListedVolError> {
        self.vol(self.strike_at(quote, expiry)?, expiry)
    }

    /// The call volatility less the put volatility at the unsigned `delta`.
    ///
    /// # Errors
    ///
    /// As [`strike_at`](Self::strike_at).
    pub fn risk_reversal(&self, delta: f64, expiry: Timestamp) -> Result<f64, ListedVolError> {
        Ok(self.vol_at(DeltaQuote::Call(delta), expiry)?
            - self.vol_at(DeltaQuote::Put(delta), expiry)?)
    }

    /// The average of the call and put volatilities at the unsigned `delta`,
    /// less the delta-neutral volatility.
    ///
    /// # Errors
    ///
    /// As [`strike_at`](Self::strike_at).
    pub fn butterfly(&self, delta: f64, expiry: Timestamp) -> Result<f64, ListedVolError> {
        let wings = self.vol_at(DeltaQuote::Call(delta), expiry)?
            + self.vol_at(DeltaQuote::Put(delta), expiry)?;
        Ok(0.5 * wings - self.vol_at(DeltaQuote::Atm, expiry)?)
    }

    /// Every no-arbitrage condition the listed smiles fail, at its worst point.
    ///
    /// Each smile is read on a grid past eight standard deviations and past its
    /// bend. A failure further out, or narrower than the grid, is not found.
    #[must_use]
    pub fn arbitrage(&self) -> Vec<ListedVolArbitrage> {
        let mut found = Vec::new();
        let smiles: Vec<SviParameters> = self
            .slices
            .iter()
            .map(|s| s.svi.scaled(self.rolled(s)))
            .collect();
        let worst = |reach: f64, amount: &dyn Fn(f64) -> f64| {
            let step = 2.0 * reach / count_to_f64(CHECK_POINTS - 1);
            (0..CHECK_POINTS)
                .map(|i| -reach + step * count_to_f64(i))
                .map(|k| (k, amount(k)))
                .min_by(|x, y| x.1.total_cmp(&y.1))
                .unwrap_or((0.0, 0.0))
        };
        for (i, (slice, svi)) in self.slices.iter().zip(&smiles).enumerate() {
            let mut report = |kind, earlier_expiry, (k, amount): (f64, f64)| {
                found.push(ListedVolArbitrage {
                    kind,
                    expiry: slice.expiry,
                    earlier_expiry,
                    strike: slice.forward * k.exp(),
                    log_moneyness: k,
                    amount,
                });
            };
            let density = worst(svi.reach(), &|k| svi.butterfly(k));
            if density.1 < -1e-9 {
                report(ArbitrageKind::Butterfly, None, density);
            }
            for side in [-1.0, 1.0] {
                let spare = 2.0 - svi.b * (1.0 + side * svi.rho);
                if spare < -1e-12 {
                    report(ArbitrageKind::Wing, None, (side * svi.reach(), spare));
                }
            }
            if i > 0 {
                let before = &smiles[i - 1];
                // Relative, so two expiries that share a smile pass.
                let gain = |k: f64| svi.total_variance(k) - before.total_variance(k);
                let fall = worst(svi.reach().max(before.reach()), &gain);
                if fall.1 < -1e-8 * before.total_variance(fall.0) {
                    report(
                        ArbitrageKind::Calendar,
                        Some(self.slices[i - 1].expiry),
                        fall,
                    );
                }
            }
        }
        found
    }

    /// The surface after spot and every forward move by `relative`, a decimal
    /// (`0.05` is up 5%). Discount factors and times stay.
    ///
    /// # Errors
    ///
    /// [`ListedVolError::InvalidNumber`] unless `relative` is finite and above
    /// `−1`.
    pub fn with_spot_shock(
        &self,
        relative: f64,
        dynamics: SmileDynamics,
    ) -> Result<Self, ListedVolError> {
        positive_finite("spot shock", relative, relative > -1.0)?;
        let mut shocked = self.clone();
        for slice in &mut shocked.slices {
            slice.forward *= 1.0 + relative;
            positive_finite("forward", slice.forward, slice.forward > 0.0)?;
            if dynamics == SmileDynamics::StickyStrike {
                slice.svi.m -= relative.ln_1p();
            }
        }
        Ok(shocked)
    }
}
