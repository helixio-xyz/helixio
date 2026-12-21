//! FX volatility surfaces: delta-quoted smiles per expiry, as a market-data
//! store.
//!
//! FX options quote in delta: a smile is an at-the-money vol and the vols of
//! puts and calls at stated deltas — `25P`, `ATM`, `25C` — under an explicit
//! [`DeltaConvention`]. Each node is a [`DeltaQuote`], the option the market
//! names, and a surface stacks one smile per expiry for one currency pair.
//!
//! A vol is read **in strike space**: at the query's forward and base
//! discount factor every node resolves to the strike at which an option of
//! its kind has its delta, and the vol interpolates linearly in log-moneyness
//! `ln(K/F)` between adjacent node strikes, flat beyond the wings. Across
//! expiries each quote's vol is linear in **total variance** `σ²τ` in the
//! surface's day count, flat in vol beyond the ends — the rule that keeps
//! calendar arbitrage out of interpolated points.
//!
//! Like the fixings and spot stores this one holds passive `f64` node vols
//! and lifts them: a view resolves the node strikes and interpolates **in the
//! pricing mode**, so a queried vol carries the adjoints of the nodes it read
//! and of the forward and discount factor that placed them, and vega per node
//! arrives on its own risk axis from the ordinary risk pass.
//!
//! The passive Garman-Kohlhagen delta arithmetic lives here too, because a
//! delta-quoted node needs it to find its strike and this layer sits below
//! the models: `delta` is contract-term arithmetic in plain `f64`, and stays
//! that way.

use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

use jiff::civil::Date;

use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;
use crate::marketdata::MarketDataError;
use crate::marketdata::fx::CurrencyPair;
use crate::models::analytic::OptionKind;
use crate::statics::daycounts::DayCountFraction;

/// The four market delta conventions: spot or forward, plain or premium-adjusted (`Pa`). A call is a
/// call on the base currency, premium in the quote currency; a
/// premium-adjusted delta subtracts the base-currency premium.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DeltaConvention {
    /// Unadjusted spot delta `ω·DF_base·N(ω d₁)`.
    Spot,
    /// Unadjusted forward delta `ω·N(ω d₁)`.
    Fwd,
    /// Premium-adjusted spot delta `ω·DF_base·(K/F)·N(ω d₂)`.
    PaSpot,
    /// Premium-adjusted forward delta `ω·(K/F)·N(ω d₂)`.
    PaFwd,
}

impl_vocabulary! {
    DeltaConvention, "delta convention";
    Spot   => "spot";
    Fwd    => "forward";
    PaSpot => "spot_premium", ["PaSpot"];
    PaFwd  => "forward_premium", ["PaFwd"];
}

impl DeltaConvention {
    /// Whether the convention scales by the base-currency discount factor.
    #[must_use]
    pub fn is_spot(self) -> bool {
        matches!(self, DeltaConvention::Spot | DeltaConvention::PaSpot)
    }

    /// Whether the convention subtracts the base-currency premium.
    #[must_use]
    pub fn is_premium_adjusted(self) -> bool {
        matches!(self, DeltaConvention::PaSpot | DeltaConvention::PaFwd)
    }
}

/// The signed Garman-Kohlhagen delta of a vanilla under `convention`, per
/// unit base notional — calls positive, puts negative — with every input in
/// the mode.
fn delta_in<R: Scalar>(
    forward: R,
    strike: R,
    vol: R,
    expiry: f64,
    df_base: R,
    convention: DeltaConvention,
    kind: OptionKind,
) -> R {
    let omega = kind.sign();
    let std_dev = vol * expiry.sqrt();
    let d1 = ((forward / strike).ln() + vol * vol * (0.5 * expiry)) / std_dev;
    let d2 = d1 - std_dev;
    let scale = if convention.is_spot() {
        df_base
    } else {
        R::from(1.0)
    };
    if convention.is_premium_adjusted() {
        scale * (strike / forward) * (d2 * omega).normal_cdf() * omega
    } else {
        scale * (d1 * omega).normal_cdf() * omega
    }
}

/// The signed Garman-Kohlhagen delta of a vanilla under `convention`, per
/// unit base notional — calls positive, puts negative. Passive contract-term
/// arithmetic: this is how a trade is *described*, not how it is priced.
#[must_use]
pub fn delta(
    forward: f64,
    strike: f64,
    vol: f64,
    expiry: f64,
    df_base: f64,
    convention: DeltaConvention,
    kind: OptionKind,
) -> f64 {
    delta_in(forward, strike, vol, expiry, df_base, convention, kind)
}

/// Where a node sits on a delta-quoted smile: the option the market names
/// and the delta it names it at. Spelled as the market does — `25P` is the
/// 25-delta put, `ATM` the delta-neutral straddle, `25C` the 25-delta call.
///
/// Two quotes are the same quote when they name the same option at the same
/// delta to the basis point, so a quote is a usable key.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DeltaQuote {
    /// A put at this unsigned delta, in `(0, 1)`.
    Put(f64),
    /// The delta-neutral at-the-money straddle.
    Atm,
    /// A call at this unsigned delta, in `(0, 1)`.
    Call(f64),
}

impl DeltaQuote {
    /// The comparable form: the side, then the delta in basis points signed
    /// so that the order runs from the lowest strike to the highest — deep
    /// puts, nearer puts, ATM, nearer calls, deep calls.
    #[allow(clippy::cast_possible_truncation)]
    fn key(self) -> (u8, i64) {
        match self {
            DeltaQuote::Put(d) => (0, (d * 10_000.0).round() as i64),
            DeltaQuote::Atm => (1, 0),
            DeltaQuote::Call(d) => (2, -((d * 10_000.0).round() as i64)),
        }
    }

    /// The unsigned delta the quote names, `None` at the money.
    #[must_use]
    pub fn delta(self) -> Option<f64> {
        match self {
            DeltaQuote::Put(d) | DeltaQuote::Call(d) => Some(d),
            DeltaQuote::Atm => None,
        }
    }

    /// The signed delta the quote names — puts negative — `None` at the
    /// money.
    #[must_use]
    pub fn signed_delta(self) -> Option<f64> {
        match self {
            DeltaQuote::Put(d) => Some(-d),
            DeltaQuote::Call(d) => Some(d),
            DeltaQuote::Atm => None,
        }
    }

    /// Whether this is the at-the-money quote.
    #[must_use]
    pub fn is_atm(self) -> bool {
        matches!(self, DeltaQuote::Atm)
    }

    /// Whether this is a call-side quote.
    #[must_use]
    pub fn is_call(self) -> bool {
        matches!(self, DeltaQuote::Call(_))
    }

    fn is_well_formed(self) -> bool {
        match self {
            DeltaQuote::Atm => true,
            DeltaQuote::Put(d) | DeltaQuote::Call(d) => d.is_finite() && d > 0.0 && d < 1.0,
        }
    }
}

impl PartialEq for DeltaQuote {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for DeltaQuote {}

impl Hash for DeltaQuote {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl PartialOrd for DeltaQuote {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DeltaQuote {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl fmt::Display for DeltaQuote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (delta, side) = match self {
            DeltaQuote::Atm => return write!(f, "ATM"),
            DeltaQuote::Put(d) => (*d, 'P'),
            DeltaQuote::Call(d) => (*d, 'C'),
        };
        // Percent, to two decimals, trailing zeros dropped: 25P, 12.5C.
        let pct = (delta * 10_000.0).round() / 100.0;
        let text = format!("{pct:.2}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        write!(f, "{text}{side}")
    }
}

impl FromStr for DeltaQuote {
    type Err = FxVolError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let token = s.trim().to_ascii_uppercase();
        if token == "ATM" {
            return Ok(DeltaQuote::Atm);
        }
        let refuse = || FxVolError::UnknownQuote(s.to_string());
        let (number, side) = token.split_at(token.len().checked_sub(1).ok_or_else(refuse)?);
        let pct: f64 = number.parse().map_err(|_| refuse())?;
        let quote = match side {
            "P" => DeltaQuote::Put(pct / 100.0),
            "C" => DeltaQuote::Call(pct / 100.0),
            _ => return Err(refuse()),
        };
        if !quote.is_well_formed() {
            return Err(refuse());
        }
        Ok(quote)
    }
}

/// A surface that cannot be built or cannot answer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FxVolError {
    /// No nodes, a delta outside `(0, 1)`, a non-positive vol, a repeated
    /// quote, smiles that do not quote the same deltas, or unsorted /
    /// duplicate expiries.
    Malformed(&'static str),
    /// No smile for the pair at any expiry.
    Empty,
    /// A quote spelling that is not `ATM`, a put `<pct>P` or a call `<pct>C`
    /// at a delta in `(0, 1)`, or a quote the surface does not carry.
    UnknownQuote(String),
    /// A quoted delta no strike reaches under the convention.
    UnreachableDelta {
        /// The signed delta asked for.
        delta: f64,
    },
    /// The node strikes a smile resolved to are not strictly increasing, so
    /// the smile cannot be read in strike space.
    NodeStrikesNotOrdered,
    /// A delta label did not settle on a strike against the smile.
    DeltaLabelDidNotConverge {
        /// The signed delta asked for.
        delta: f64,
    },
    /// A substituted view was handed the wrong number of parameters.
    ParameterCountMismatch {
        /// How many the surface has.
        expected: usize,
        /// How many were supplied.
        given: usize,
    },
}

impl fmt::Display for FxVolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FxVolError::Malformed(why) => write!(f, "malformed FX vol surface: {why}"),
            FxVolError::Empty => write!(f, "the FX vol surface has no smiles"),
            FxVolError::UnknownQuote(s) => write!(
                f,
                "{s:?} is not a smile quote: ATM, a put such as 25P or a call such as 25C"
            ),
            FxVolError::UnreachableDelta { delta } => {
                write!(
                    f,
                    "no strike has delta {delta} under the surface's convention"
                )
            }
            FxVolError::NodeStrikesNotOrdered => write!(
                f,
                "the smile's node strikes are not increasing from puts to calls"
            ),
            FxVolError::DeltaLabelDidNotConverge { delta } => {
                write!(f, "the strike of delta {delta} did not settle on the smile")
            }
            FxVolError::ParameterCountMismatch { expected, given } => write!(
                f,
                "this surface has {expected} node vols, but {given} were supplied"
            ),
        }
    }
}

impl std::error::Error for FxVolError {}

impl From<FxVolError> for MarketDataError {
    fn from(e: FxVolError) -> Self {
        match e {
            FxVolError::ParameterCountMismatch { expected, given } => {
                MarketDataError::ParameterCountMismatch { expected, given }
            }
            FxVolError::Malformed(why) => MarketDataError::Malformed(why),
            FxVolError::Empty => MarketDataError::Malformed("empty FX vol surface"),
            FxVolError::UnknownQuote(_) => {
                MarketDataError::Malformed("a smile quote the surface does not carry")
            }
            FxVolError::UnreachableDelta { .. } => {
                MarketDataError::Malformed("a quoted delta no strike reaches")
            }
            FxVolError::NodeStrikesNotOrdered => {
                MarketDataError::Malformed("the smile's node strikes are not increasing")
            }
            FxVolError::DeltaLabelDidNotConverge { .. } => {
                MarketDataError::Malformed("a delta label did not settle on the smile")
            }
        }
    }
}

/// One expiry's smile: `(quote, vol)` nodes, from the lowest strike's quote
/// to the highest's — puts, ATM, calls.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxVolSmile {
    quotes: Vec<DeltaQuote>,
    vols: Vec<f64>,
}

impl FxVolSmile {
    /// A smile from `(quote, vol)` nodes, sorted into quote order.
    ///
    /// # Errors
    /// [`FxVolError::Malformed`] on no nodes, a delta outside `(0, 1)`, a
    /// non-positive vol, or the same quote twice.
    pub fn new(nodes: &[(DeltaQuote, f64)]) -> Result<Self, FxVolError> {
        if nodes.is_empty() {
            return Err(FxVolError::Malformed("a smile needs at least one node"));
        }
        let mut sorted: Vec<(DeltaQuote, f64)> = nodes.to_vec();
        sorted.sort_by_key(|(q, _)| *q);
        for (i, (quote, vol)) in sorted.iter().enumerate() {
            if !quote.is_well_formed() {
                return Err(FxVolError::Malformed("a quoted delta must lie in (0, 1)"));
            }
            if vol.is_nan() || *vol <= 0.0 {
                return Err(FxVolError::Malformed(
                    "a node vol must be strictly positive",
                ));
            }
            if i > 0 && sorted[i - 1].0 == *quote {
                return Err(FxVolError::Malformed("the same quote twice on one smile"));
            }
        }
        Ok(FxVolSmile {
            quotes: sorted.iter().map(|n| n.0).collect(),
            vols: sorted.iter().map(|n| n.1).collect(),
        })
    }

    /// The market's three-quote smile: the ATM vol, and the 25-delta wings
    /// from a risk reversal and a butterfly —
    /// `σ_25P = atm + bf − rr/2`, `σ_25C = atm + bf + rr/2`.
    ///
    /// # Errors
    /// As [`new`](Self::new).
    pub fn from_quotes(atm: f64, risk_reversal: f64, butterfly: f64) -> Result<Self, FxVolError> {
        Self::new(&[
            (DeltaQuote::Put(0.25), atm + butterfly - risk_reversal / 2.0),
            (DeltaQuote::Atm, atm),
            (
                DeltaQuote::Call(0.25),
                atm + butterfly + risk_reversal / 2.0,
            ),
        ])
    }

    /// The node quotes, in smile order.
    #[must_use]
    pub fn quotes(&self) -> &[DeltaQuote] {
        &self.quotes
    }

    /// The node vols, in smile order.
    #[must_use]
    pub fn vols(&self) -> &[f64] {
        &self.vols
    }

    /// The position of `quote` on this smile, if it carries one.
    fn position(&self, quote: DeltaQuote) -> Option<usize> {
        self.quotes.iter().position(|q| *q == quote)
    }

    fn len(&self) -> usize {
        self.vols.len()
    }
}

/// One number the interbank market quotes for an expiry's smile: the ATM vol,
/// a risk reversal or a butterfly, the last two at a delta in whole percent.
/// Spelled as the market spells it — `ATM`, `25RR`, `25BF`, `10RR`, `10BF`.
///
/// A smile is three or five such numbers; [`smile_from_market_quotes`] turns
/// them into the node vols a surface holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FxVolQuote {
    /// The at-the-money vol.
    Atm,
    /// The risk reversal at this delta, in percent: call wing less put wing.
    RiskReversal(u8),
    /// The butterfly at this delta, in percent: the wings' average over ATM
    /// (smile form) or the strangle's single vol over ATM (broker form).
    Butterfly(u8),
}

impl fmt::Display for FxVolQuote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FxVolQuote::Atm => write!(f, "ATM"),
            FxVolQuote::RiskReversal(d) => write!(f, "{d}RR"),
            FxVolQuote::Butterfly(d) => write!(f, "{d}BF"),
        }
    }
}

impl FromStr for FxVolQuote {
    type Err = FxVolError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let token = s.trim().to_ascii_uppercase();
        if token == "ATM" {
            return Ok(FxVolQuote::Atm);
        }
        let refuse = || FxVolError::UnknownQuote(s.to_string());
        let (number, kind) = if let Some(n) = token.strip_suffix("RR") {
            (n, FxVolQuote::RiskReversal as fn(u8) -> FxVolQuote)
        } else if let Some(n) = token.strip_suffix("BF") {
            (n, FxVolQuote::Butterfly as fn(u8) -> FxVolQuote)
        } else {
            return Err(refuse());
        };
        let delta: u8 = number.parse().map_err(|_| refuse())?;
        if delta == 0 || delta >= 50 {
            return Err(refuse());
        }
        Ok(kind(delta))
    }
}

/// The smile one expiry's market quotes give, under the smile-butterfly
/// form: `ATM`, and for each delta `d` quoted with both its risk reversal and
/// its butterfly, `σ_dP = atm + bf − rr/2` and `σ_dC = atm + bf + rr/2`.
///
/// # Errors
/// [`FxVolError::Malformed`] with no ATM, a delta quoted with only one of
/// its risk reversal and butterfly, or a node the smile refuses (see
/// [`FxVolSmile::new`]).
pub fn smile_from_market_quotes(quotes: &[(FxVolQuote, f64)]) -> Result<FxVolSmile, FxVolError> {
    let atm = quotes
        .iter()
        .find(|(q, _)| *q == FxVolQuote::Atm)
        .map(|(_, v)| *v)
        .ok_or(FxVolError::Malformed("a smile's quotes need an ATM vol"))?;
    let mut nodes = vec![(DeltaQuote::Atm, atm)];
    let mut deltas: Vec<u8> = quotes
        .iter()
        .filter_map(|(q, _)| match q {
            FxVolQuote::RiskReversal(d) | FxVolQuote::Butterfly(d) => Some(*d),
            FxVolQuote::Atm => None,
        })
        .collect();
    deltas.sort_unstable();
    deltas.dedup();
    for d in deltas {
        let find = |want: FxVolQuote| quotes.iter().find(|(q, _)| *q == want).map(|(_, v)| *v);
        let (Some(rr), Some(bf)) = (
            find(FxVolQuote::RiskReversal(d)),
            find(FxVolQuote::Butterfly(d)),
        ) else {
            return Err(FxVolError::Malformed(
                "a delta's risk reversal and butterfly are quoted together",
            ));
        };
        let delta = f64::from(d) / 100.0;
        nodes.push((DeltaQuote::Put(delta), atm + bf - rr / 2.0));
        nodes.push((DeltaQuote::Call(delta), atm + bf + rr / 2.0));
    }
    FxVolSmile::new(&nodes)
}

/// The strike at which an option of the quote's kind has the quote's delta,
/// under `convention`, at the node's own `vol` — the forward, the discount
/// factor and the vol in the mode, so the strike carries their adjoints.
///
/// The unadjusted conventions invert in closed form. A premium-adjusted
/// quote is solved passively on the market branch by
/// [`strike_from_delta`](crate::models::fx_option::strike_from_delta) and the
/// solution reattached through the implicit-function rule: the delta
/// residual in the mode, divided by its passive slope in strike, is what a
/// move of the inputs does to the strike — the value reproduced exactly, the
/// first derivatives carried.
pub(crate) fn node_strike_in<R: Scalar>(
    quote: DeltaQuote,
    vol: R,
    forward: R,
    expiry: f64,
    df_base: R,
    convention: DeltaConvention,
) -> Result<R, FxVolError> {
    let half_var = vol * vol * (0.5 * expiry);
    let Some(signed) = quote.signed_delta() else {
        return Ok(if convention.is_premium_adjusted() {
            forward * (-half_var).exponential()
        } else {
            forward * half_var.exponential()
        });
    };
    let kind = if signed > 0.0 {
        OptionKind::Call
    } else {
        OptionKind::Put
    };
    let omega = kind.sign();
    if !convention.is_premium_adjusted() {
        let scale = if convention.is_spot() {
            df_base
        } else {
            R::from(1.0)
        };
        let scaled = R::from(signed) / scale;
        // Open at both ends: a delta of one has its strike at zero and a
        // delta of zero has it at infinity, and neither is a strike.
        let magnitude = scaled.value().abs();
        if !(magnitude > 0.0 && magnitude < 1.0) {
            return Err(FxVolError::UnreachableDelta { delta: signed });
        }
        let quantile = (scaled * omega).normal_quantile() * omega;
        return Ok(forward * (half_var - quantile * vol * expiry.sqrt()).exponential());
    }
    let strike = crate::models::fx_option::strike_from_delta(
        signed,
        forward.value(),
        vol.value(),
        expiry,
        df_base.value(),
        convention,
    )
    .map_err(|_| FxVolError::UnreachableDelta { delta: signed })?;
    // The residual in the mode at the passive solution, and its passive
    // slope in strike by a central difference.
    let residual = delta_in(
        forward,
        R::from(strike),
        vol,
        expiry,
        df_base,
        convention,
        kind,
    );
    let h = 1e-7 * strike;
    let slope = (delta(
        forward.value(),
        strike + h,
        vol.value(),
        expiry,
        df_base.value(),
        convention,
        kind,
    ) - delta(
        forward.value(),
        strike - h,
        vol.value(),
        expiry,
        df_base.value(),
        convention,
        kind,
    )) / (2.0 * h);
    Ok(R::from(strike) - (residual - residual.value()) / slope)
}

/// The vol at `strike` on a smile whose node vols are `vols` in the mode:
/// every node placed at its strike, then linear in `ln(K/F)` between the
/// adjacent node strikes and flat beyond the wings. A single node is the
/// whole smile.
fn read_smile_in<R: Scalar>(
    quotes: &[DeltaQuote],
    vols: &[R],
    expiry: f64,
    strike: f64,
    forward: R,
    df_base: R,
    convention: DeltaConvention,
) -> Result<R, FxVolError> {
    let n = quotes.len();
    if n == 1 {
        return Ok(vols[0]);
    }
    let mut moneyness: Vec<R> = Vec::with_capacity(n);
    for (quote, vol) in quotes.iter().zip(vols) {
        let k = node_strike_in(*quote, *vol, forward, expiry, df_base, convention)?;
        moneyness.push((k / forward).ln());
    }
    if moneyness.windows(2).any(|w| w[1].value() <= w[0].value()) {
        return Err(FxVolError::NodeStrikesNotOrdered);
    }
    let x = (R::from(strike) / forward).ln();
    let xv = x.value();
    if xv <= moneyness[0].value() {
        return Ok(vols[0]);
    }
    if xv >= moneyness[n - 1].value() {
        return Ok(vols[n - 1]);
    }
    let hi = moneyness.partition_point(|m| m.value() < xv);
    let lo = hi - 1;
    let w = (x - moneyness[lo]) / (moneyness[hi] - moneyness[lo]);
    Ok(vols[lo] + (vols[hi] - vols[lo]) * w)
}

/// A delta-quoted vol surface for one pair: one smile per expiry, every
/// smile quoting the same deltas.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FxVolSurface {
    pair: CurrencyPair,
    convention: DeltaConvention,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    reference: Date,
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    expiries: Vec<Date>,
    smiles: Vec<FxVolSmile>,
    /// Every node vol, smile by smile — the free parameters.
    flat: Vec<f64>,
    /// The day count the total variance `σ²τ` is measured in.
    ///
    /// A vol is a quote *per unit of time*, so it cannot be read back without
    /// the measure it was quoted under — unlike a discount factor, which is a
    /// pure number at a date. ACT/365 fixed by default, which is what all
    /// four major FX markets quote.
    day_count: DayCountFraction,
}

impl FxVolSurface {
    /// This surface with every node vol multiplied by `factor` — a relative
    /// vol shock. Expiries, quotes, convention and day count carry over, so
    /// each smile keeps its shape.
    ///
    /// A positive factor keeps every node positive and finite, so this
    /// cannot fail; a caller refuses a non-positive one first.
    #[must_use]
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            smiles: self
                .smiles
                .iter()
                .map(|smile| FxVolSmile {
                    quotes: smile.quotes.clone(),
                    vols: smile.vols.iter().map(|v| v * factor).collect(),
                })
                .collect(),
            flat: self.flat.iter().map(|v| v * factor).collect(),
            ..self.clone()
        }
    }

    /// This surface with each node vol replaced by `f(expiry_years, vol)`,
    /// the expiry in years Act/365F from the surface's reference date — a vol
    /// shock by expiry, reaching every quote of a smile. `None` when a node
    /// leaves `(0, ∞)`. The smiles and the flat parameter list stay in step.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(f64, f64) -> f64) -> Option<Self> {
        self.mapped_nodes(|years, _quote, vol| f(years, vol))
    }

    /// [`mapped`](Self::mapped) with each node's quote as well:
    /// `f(expiry_years, quote, vol)` — a smile-shape shock reads the node's
    /// side of ATM from it.
    #[must_use]
    pub fn mapped_nodes(&self, f: impl Fn(f64, DeltaQuote, f64) -> f64) -> Option<Self> {
        let smiles: Vec<FxVolSmile> = self
            .expiries
            .iter()
            .zip(&self.smiles)
            .map(|(expiry, smile)| {
                let years = DayCountFraction::Act365Fixed.year_fraction(self.reference, *expiry);
                FxVolSmile {
                    quotes: smile.quotes.clone(),
                    vols: smile
                        .quotes
                        .iter()
                        .zip(&smile.vols)
                        .map(|(quote, v)| f(years, *quote, *v))
                        .collect(),
                }
            })
            .collect();
        let flat: Vec<f64> = smiles.iter().flat_map(|s| s.vols.iter().copied()).collect();
        flat.iter()
            .all(|v| v.is_finite() && *v > 0.0)
            .then(|| Self {
                smiles,
                flat,
                ..self.clone()
            })
    }

    /// A surface from `(expiry, smile)` pairs, sorted by expiry.
    ///
    /// # Errors
    /// [`FxVolError::Empty`] with no smiles; [`FxVolError::Malformed`] for a
    /// duplicate expiry, one on or before the reference date, or smiles that
    /// do not quote the same deltas.
    pub fn new(
        pair: CurrencyPair,
        convention: DeltaConvention,
        reference: Date,
        smiles: Vec<(Date, FxVolSmile)>,
    ) -> Result<Self, FxVolError> {
        if smiles.is_empty() {
            return Err(FxVolError::Empty);
        }
        let mut sorted = smiles;
        sorted.sort_by_key(|(d, _)| *d);
        for (i, (d, smile)) in sorted.iter().enumerate() {
            if *d <= reference {
                return Err(FxVolError::Malformed(
                    "a smile's expiry must follow the reference date",
                ));
            }
            if i > 0 && sorted[i - 1].0 == *d {
                return Err(FxVolError::Malformed("duplicate expiry"));
            }
            if smile.quotes != sorted[0].1.quotes {
                return Err(FxVolError::Malformed(
                    "every smile of a surface must quote the same deltas",
                ));
            }
        }
        let flat = sorted.iter().flat_map(|(_, s)| s.vols.clone()).collect();
        Ok(FxVolSurface {
            pair,
            convention,
            reference,
            expiries: sorted.iter().map(|(d, _)| *d).collect(),
            smiles: sorted.into_iter().map(|(_, s)| s).collect(),
            flat,
            day_count: DayCountFraction::Act365Fixed,
        })
    }

    /// This surface with its total variance measured under `day_count`.
    ///
    /// The interpolation rule is untouched: linear in `σ²τ` between expiries
    /// and flat in vol beyond the last is a statement about the shape of total
    /// variance, not about how `τ` is counted.
    #[must_use]
    pub fn with_day_count(mut self, day_count: DayCountFraction) -> Self {
        self.day_count = day_count;
        self
    }

    /// The day count the total variance is measured in.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.day_count
    }

    /// The pair the surface belongs to.
    #[must_use]
    pub fn pair(&self) -> CurrencyPair {
        self.pair
    }

    /// The delta convention the smiles are quoted under.
    #[must_use]
    pub fn convention(&self) -> DeltaConvention {
        self.convention
    }

    /// The reference date time is measured from.
    #[must_use]
    pub fn reference_date(&self) -> Date {
        self.reference
    }

    /// The smile expiries, ascending.
    #[must_use]
    pub fn expiries(&self) -> &[Date] {
        &self.expiries
    }

    /// The quotes every smile carries, in smile order.
    #[must_use]
    pub fn quotes(&self) -> &[DeltaQuote] {
        &self.smiles[0].quotes
    }

    /// The smile stored at exactly `expiry`, or `None` where the surface
    /// holds no smile on that date — a reading of what was stored, not an
    /// interpolation, which is what [`FxVolView::vol_at_strike`] does.
    #[must_use]
    pub fn smile(&self, expiry: Date) -> Option<&FxVolSmile> {
        self.expiries
            .iter()
            .position(|d| *d == expiry)
            .map(|i| &self.smiles[i])
    }

    /// The free parameters — every node vol, smile by smile.
    #[must_use]
    pub fn parameters(&self) -> &[f64] {
        &self.flat
    }

    /// `(expiry, quote)` per parameter, in parameter order.
    #[must_use]
    pub fn parameter_keys(&self) -> Vec<(Date, DeltaQuote)> {
        self.expiries
            .iter()
            .zip(&self.smiles)
            .flat_map(|(d, s)| s.quotes.iter().map(move |q| (*d, *q)))
            .collect()
    }

    /// How many parameters the surface holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.flat.len()
    }

    /// Whether the surface holds no parameters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.flat.is_empty()
    }

    /// The surface at mode `R`: the passive lift borrows, every active mode
    /// converts.
    #[must_use]
    pub fn view<R: Scalar>(&self) -> FxVolView<'_, R> {
        FxVolView {
            data: self,
            params: R::lift(&self.flat),
        }
    }

    /// The surface over a caller's parameter vector.
    ///
    /// # Errors
    /// [`FxVolError::ParameterCountMismatch`] on the wrong length.
    pub fn view_with<'a, R: Scalar>(
        &'a self,
        params: &'a [R],
    ) -> Result<FxVolView<'a, R>, FxVolError> {
        if params.len() != self.flat.len() {
            return Err(FxVolError::ParameterCountMismatch {
                expected: self.flat.len(),
                given: params.len(),
            });
        }
        Ok(FxVolView {
            data: self,
            params: Cow::Borrowed(params),
        })
    }

    fn tau(&self, date: Date) -> f64 {
        self.day_count.year_fraction(self.reference, date)
    }

    /// The parameter offset of smile `k`.
    fn offset(&self, k: usize) -> usize {
        self.smiles[..k].iter().map(FxVolSmile::len).sum()
    }
}

/// A surface lifted into mode `R`.
#[derive(Clone, Debug)]
pub struct FxVolView<'a, R: Scalar> {
    data: &'a FxVolSurface,
    params: Cow<'a, [R]>,
}

const DELTA_LABEL_ITERS: usize = 64;
const DELTA_LABEL_TOL: f64 = 1e-12;

impl<'a, R: Scalar> FxVolView<'a, R> {
    /// The lifted node vols, in parameter order.
    #[must_use]
    pub fn parameters(&self) -> &[R] {
        self.params.as_ref()
    }

    /// The surface's convention.
    #[must_use]
    pub fn convention(&self) -> DeltaConvention {
        self.data.convention
    }

    /// The year fraction from the surface's reference date to `date`, in the
    /// measure the surface's quotes are per unit of.
    ///
    /// **A pricer asks for this rather than counting the option's life for
    /// itself.** A volatility is a quote per unit of time, so the measure is
    /// half the quote: a caller that counts its own time is pricing under a
    /// convention nobody stated, and the surface's own would then reach the
    /// interpolation between expiries and nothing else.
    #[must_use]
    pub fn year_fraction(&self, date: Date) -> f64 {
        self.data.tau(date)
    }

    /// The day count the surface's total variance is measured in.
    #[must_use]
    pub fn day_count(&self) -> DayCountFraction {
        self.data.day_count()
    }

    /// The node vols of smile `k`, in the mode.
    fn smile_vols(&self, k: usize) -> &[R] {
        let off = self.data.offset(k);
        &self.params.as_ref()[off..off + self.data.smiles[k].len()]
    }

    /// The smile at `expiry`: each quote's vol linear in total variance
    /// between the neighbouring stored smiles, flat in vol beyond the ends,
    /// a stored expiry's own vols exactly.
    ///
    /// # Errors
    /// [`FxVolError::Malformed`] if `expiry` is on or before the reference.
    fn smile_at(&self, expiry: Date) -> Result<Cow<'_, [R]>, FxVolError> {
        let t = self.data.tau(expiry);
        if t <= 0.0 {
            return Err(FxVolError::Malformed(
                "an option expiry must follow the surface's reference date",
            ));
        }
        let exp = &self.data.expiries;
        let hi = exp.partition_point(|d| *d < expiry);
        if hi == 0 {
            return Ok(Cow::Borrowed(self.smile_vols(0)));
        }
        if hi == exp.len() {
            return Ok(Cow::Borrowed(self.smile_vols(exp.len() - 1)));
        }
        if exp[hi] == expiry {
            return Ok(Cow::Borrowed(self.smile_vols(hi)));
        }
        let (t0, t1) = (self.data.tau(exp[hi - 1]), self.data.tau(exp[hi]));
        let w = (t - t0) / (t1 - t0);
        let blended: Vec<R> = self
            .smile_vols(hi - 1)
            .iter()
            .zip(self.smile_vols(hi))
            .map(|(v0, v1)| {
                let variance = (*v0 * *v0 * t0) * (1.0 - w) + (*v1 * *v1 * t1) * w;
                (variance / t).sqrt()
            })
            .collect();
        Ok(Cow::Owned(blended))
    }

    /// The vol the surface holds for `quote` at `expiry`, in the mode:
    /// the node itself, or its blend in total variance between the
    /// neighbouring stored expiries. A node read, not a strike read — the
    /// vol a market quote names before any strike is resolved.
    ///
    /// # Errors
    /// [`FxVolError::UnknownQuote`] if the surface does not carry the quote;
    /// [`FxVolError::Malformed`] if `expiry` is on or before the reference.
    pub fn vol_at_quote(&self, expiry: Date, quote: DeltaQuote) -> Result<R, FxVolError> {
        let at = self.data.smiles[0]
            .position(quote)
            .ok_or_else(|| FxVolError::UnknownQuote(quote.to_string()))?;
        Ok(self.smile_at(expiry)?[at])
    }

    /// The vol at `strike` for an option expiring at `expiry`, in the mode:
    /// the smile at `expiry` placed on the strike axis at `forward` and
    /// `df_base`, then linear in log-moneyness between the adjacent node
    /// strikes and flat beyond the wings. A node's own strike reads back the
    /// node's vol exactly.
    ///
    /// The forward and the discount factor are in the mode, so the vol
    /// carries their adjoints as well as the nodes' — sticky delta: a curve
    /// move shifts where the strike sits on the smile.
    ///
    /// # Errors
    /// [`FxVolError::Malformed`] if `expiry` is on or before the reference;
    /// [`FxVolError::UnreachableDelta`] if a node's delta has no strike at
    /// these inputs; [`FxVolError::NodeStrikesNotOrdered`] if the nodes do
    /// not resolve to increasing strikes.
    pub fn vol_at_strike(
        &self,
        expiry: Date,
        strike: f64,
        forward: R,
        df_base: R,
    ) -> Result<R, FxVolError> {
        let vols = self.smile_at(expiry)?;
        read_smile_in(
            self.data.quotes(),
            vols.as_ref(),
            self.data.tau(expiry),
            strike,
            forward,
            df_base,
            self.data.convention,
        )
    }

    /// The strike at which an option expiring at `expiry` has the signed
    /// `delta` — calls positive, puts negative — against this smile: the
    /// strike↔vol fixed point, on passive values, since a delta-labelled
    /// trade is booked at the strike it resolves to and that strike is then
    /// a contract term.
    ///
    /// # Errors
    /// [`FxVolError::UnreachableDelta`] if no strike has the delta;
    /// [`FxVolError::DeltaLabelDidNotConverge`] after the iteration budget;
    /// otherwise as [`vol_at_strike`](Self::vol_at_strike).
    pub fn strike_at_delta(
        &self,
        expiry: Date,
        delta: f64,
        forward: f64,
        df_base: f64,
    ) -> Result<f64, FxVolError> {
        let passive = self.passive();
        let t = self.data.tau(expiry);
        let convention = self.data.convention;
        let start = passive.smile_at(expiry)?;
        let at = self.data.smiles[0].position(DeltaQuote::Atm).unwrap_or(0);
        let mut vol = start[at];
        for _ in 0..DELTA_LABEL_ITERS {
            let strike = crate::models::fx_option::strike_from_delta(
                delta, forward, vol, t, df_base, convention,
            )
            .map_err(|_| FxVolError::UnreachableDelta { delta })?;
            let next = passive.vol_at_strike(expiry, strike, forward, df_base)?;
            if (next - vol).abs() < DELTA_LABEL_TOL {
                return Ok(strike);
            }
            vol = f64::midpoint(vol, next);
        }
        Err(FxVolError::DeltaLabelDidNotConverge { delta })
    }

    /// The derivative-free projection.
    #[must_use]
    pub fn passive(&self) -> FxVolView<'a, f64> {
        self.data.view::<f64>()
    }
}

#[cfg(test)]
mod tests {
    use super::{DeltaConvention, DeltaQuote, FxVolError, FxVolSmile, FxVolSurface, delta};
    use crate::marketdata::fx::CurrencyPair;
    use crate::models::analytic::OptionKind;
    use crate::models::fx_option::{atm_delta_neutral_strike, strike_from_delta};
    use crate::qad::FirstOrderForward;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }

    fn pair() -> CurrencyPair {
        CurrencyPair::new(
            "EUR".parse().expect("a currency"),
            "USD".parse().expect("a currency"),
        )
    }

    fn one_smile(convention: DeltaConvention, smile: FxVolSmile) -> FxVolSurface {
        FxVolSurface::new(
            pair(),
            convention,
            d(2026, 1, 1),
            vec![(d(2027, 1, 1), smile)],
        )
        .expect("well formed")
    }

    #[test]
    fn a_quote_is_spelled_as_the_market_spells_it() {
        for (text, quote) in [
            ("25P", DeltaQuote::Put(0.25)),
            ("ATM", DeltaQuote::Atm),
            ("25C", DeltaQuote::Call(0.25)),
            ("10P", DeltaQuote::Put(0.10)),
            ("12.5C", DeltaQuote::Call(0.125)),
        ] {
            assert_eq!(text.parse::<DeltaQuote>().expect("a quote"), quote);
            assert_eq!(quote.to_string(), text);
        }
        assert_eq!(
            "atm".parse::<DeltaQuote>().expect("case-free"),
            DeltaQuote::Atm
        );
        assert_eq!(
            " 25p ".parse::<DeltaQuote>().expect("trimmed"),
            DeltaQuote::Put(0.25)
        );
        for bad in ["", "P", "25", "25X", "0P", "100C", "-25P", "ATMF"] {
            assert!(
                matches!(bad.parse::<DeltaQuote>(), Err(FxVolError::UnknownQuote(_))),
                "{bad:?} parsed"
            );
        }
        // Quotes order from the lowest strike to the highest.
        let mut quotes = vec![
            DeltaQuote::Call(0.10),
            DeltaQuote::Atm,
            DeltaQuote::Put(0.10),
            DeltaQuote::Call(0.25),
            DeltaQuote::Put(0.25),
        ];
        quotes.sort();
        assert_eq!(
            quotes,
            [
                DeltaQuote::Put(0.10),
                DeltaQuote::Put(0.25),
                DeltaQuote::Atm,
                DeltaQuote::Call(0.25),
                DeltaQuote::Call(0.10),
            ]
        );
    }

    #[test]
    fn a_malformed_smile_or_surface_is_refused() {
        assert!(FxVolSmile::new(&[]).is_err());
        assert!(FxVolSmile::new(&[(DeltaQuote::Put(1.0), 0.1)]).is_err());
        assert!(FxVolSmile::new(&[(DeltaQuote::Call(0.0), 0.1)]).is_err());
        assert!(FxVolSmile::new(&[(DeltaQuote::Atm, 0.0)]).is_err());
        assert!(FxVolSmile::new(&[(DeltaQuote::Atm, 0.1), (DeltaQuote::Atm, 0.2)]).is_err());
        let smile = FxVolSmile::from_quotes(0.10, 0.01, 0.002).expect("well formed");
        assert_eq!(
            smile.quotes(),
            &[
                DeltaQuote::Put(0.25),
                DeltaQuote::Atm,
                DeltaQuote::Call(0.25)
            ]
        );
        assert_eq!(
            smile.vols(),
            &[0.10 + 0.002 - 0.005, 0.10, 0.10 + 0.002 + 0.005]
        );
        assert!(FxVolSurface::new(pair(), DeltaConvention::Fwd, d(2026, 1, 1), vec![]).is_err());
        assert!(
            FxVolSurface::new(
                pair(),
                DeltaConvention::Fwd,
                d(2026, 1, 1),
                vec![(d(2026, 1, 1), smile.clone())]
            )
            .is_err()
        );
        // Every smile quotes the same deltas.
        let other = FxVolSmile::new(&[(DeltaQuote::Atm, 0.1)]).expect("well formed");
        assert!(
            FxVolSurface::new(
                pair(),
                DeltaConvention::Fwd,
                d(2026, 1, 1),
                vec![(d(2027, 1, 1), smile), (d(2028, 1, 1), other)]
            )
            .is_err()
        );
    }

    /// A node's own strike reads back the node's vol, exactly, under every
    /// convention — the smile passes through its quotes.
    #[test]
    fn a_nodes_own_strike_reads_back_its_vol() {
        let (f, df) = (1.10, 0.98);
        for convention in [
            DeltaConvention::Spot,
            DeltaConvention::Fwd,
            DeltaConvention::PaSpot,
            DeltaConvention::PaFwd,
        ] {
            let s = one_smile(
                convention,
                FxVolSmile::from_quotes(0.10, 0.02, 0.004).expect("well formed"),
            );
            let v = s.view::<f64>();
            let t = s.tau(d(2027, 1, 1));
            let smile = s.smile(d(2027, 1, 1)).expect("stored");
            for (quote, vol) in smile.quotes().iter().zip(smile.vols()) {
                let k = match quote.signed_delta() {
                    None => atm_delta_neutral_strike(f, *vol, t, convention),
                    Some(delta) => {
                        strike_from_delta(delta, f, *vol, t, df, convention).expect("reachable")
                    }
                };
                let read = v.vol_at_strike(d(2027, 1, 1), k, f, df).expect("reads");
                assert!(
                    (read - vol).abs() < 1e-12,
                    "{convention:?} {quote}: {read} vs {vol}"
                );
                // And the node quote reads the node vol directly.
                assert_eq!(
                    v.vol_at_quote(d(2027, 1, 1), *quote).expect("carried"),
                    *vol
                );
            }
        }
    }

    /// Between two nodes the read is linear in log-moneyness; beyond the
    /// wings it is flat.
    #[test]
    fn a_strike_between_nodes_reads_the_log_moneyness_weighting() {
        let (f, df) = (1.10, 0.98);
        let s = one_smile(
            DeltaConvention::Fwd,
            FxVolSmile::from_quotes(0.10, 0.02, 0.004).expect("well formed"),
        );
        let v = s.view::<f64>();
        let t = s.tau(d(2027, 1, 1));
        let smile = s.smile(d(2027, 1, 1)).expect("stored");
        let (atm_vol, call_vol) = (smile.vols()[1], smile.vols()[2]);
        let k_atm = atm_delta_neutral_strike(f, atm_vol, t, DeltaConvention::Fwd);
        let k_call = strike_from_delta(0.25, f, call_vol, t, df, DeltaConvention::Fwd).expect("ok");
        let k = (k_atm * k_call).sqrt();
        let w = ((k / f).ln() - (k_atm / f).ln()) / ((k_call / f).ln() - (k_atm / f).ln());
        let expected = atm_vol + (call_vol - atm_vol) * w;
        let read = v.vol_at_strike(d(2027, 1, 1), k, f, df).expect("reads");
        assert!((read - expected).abs() < 1e-14, "{read} vs {expected}");
        assert!((w - 0.5).abs() < 1e-12, "the geometric mid is the log mid");
        // Flat beyond the wings.
        let put_vol = smile.vols()[0];
        assert_eq!(
            v.vol_at_strike(d(2027, 1, 1), 0.5, f, df).expect("reads"),
            put_vol
        );
        assert_eq!(
            v.vol_at_strike(d(2027, 1, 1), 2.5, f, df).expect("reads"),
            call_vol
        );
        // A single node is the whole smile.
        let flat = one_smile(
            DeltaConvention::Fwd,
            FxVolSmile::new(&[(DeltaQuote::Atm, 0.12)]).expect("well formed"),
        );
        assert_eq!(
            flat.view::<f64>()
                .vol_at_strike(d(2027, 1, 1), 0.7, f, df)
                .expect("reads"),
            0.12
        );
    }

    /// Halfway in time between two stored smiles, a quote's vol sits on the
    /// total-variance line, not the vol line, and the surface is flat in
    /// vol beyond its ends.
    #[test]
    fn a_mid_expiry_query_sits_on_the_total_variance_line() {
        let s = FxVolSurface::new(
            pair(),
            DeltaConvention::Fwd,
            d(2026, 1, 1),
            vec![
                (
                    d(2027, 1, 1),
                    FxVolSmile::new(&[(DeltaQuote::Atm, 0.10)]).expect("well formed"),
                ),
                (
                    d(2028, 1, 1),
                    FxVolSmile::new(&[(DeltaQuote::Atm, 0.14)]).expect("well formed"),
                ),
            ],
        )
        .expect("well formed");
        let v = s.view::<f64>();
        let (t0, t1) = (s.tau(d(2027, 1, 1)), s.tau(d(2028, 1, 1)));
        let mid = d(2027, 7, 2);
        let t = s.tau(mid);
        let w = (t - t0) / (t1 - t0);
        let expected_var = 0.01 * t0 * (1.0 - w) + 0.0196 * t1 * w;
        let got = v.vol_at_quote(mid, DeltaQuote::Atm).expect("in range");
        assert!((got * got * t - expected_var).abs() < 1e-15, "{got}");
        // The strike read at the mid expiry is the same number: one node.
        assert_eq!(v.vol_at_strike(mid, 1.0, 1.1, 0.98).expect("reads"), got);
        // Flat beyond the ends.
        assert_eq!(
            v.vol_at_quote(d(2026, 6, 1), DeltaQuote::Atm).expect("ok"),
            0.10
        );
        assert_eq!(
            v.vol_at_quote(d(2030, 1, 1), DeltaQuote::Atm).expect("ok"),
            0.14
        );
        assert!(matches!(
            v.vol_at_quote(mid, DeltaQuote::Put(0.25)),
            Err(FxVolError::UnknownQuote(_))
        ));
    }

    /// A delta label settles on a strike whose delta, at the vol the smile
    /// reads there, is the label's.
    #[test]
    fn a_delta_label_settles_on_its_strike() {
        let (f, df) = (1.10, 0.98);
        let s = one_smile(
            DeltaConvention::Fwd,
            FxVolSmile::from_quotes(0.10, 0.02, 0.004).expect("well formed"),
        );
        let v = s.view::<f64>();
        let t = s.tau(d(2027, 1, 1));
        for (target, kind) in [
            (-0.25, OptionKind::Put),
            (0.4, OptionKind::Call),
            (-0.6, OptionKind::Put),
        ] {
            let k = v
                .strike_at_delta(d(2027, 1, 1), target, f, df)
                .expect("settles");
            let vol = v.vol_at_strike(d(2027, 1, 1), k, f, df).expect("reads");
            let back = delta(f, k, vol, t, df, DeltaConvention::Fwd, kind);
            assert!((back - target).abs() < 1e-9, "{back} vs {target}");
        }
        assert!(matches!(
            v.strike_at_delta(d(2027, 1, 1), 1.5, f, df),
            Err(FxVolError::UnreachableDelta { .. })
        ));
    }

    /// A read in forward mode carries the derivative a bump reproduces: in a
    /// node vol, in the forward, and in the discount factor, under a
    /// premium-adjusted convention where the node strike is a solved value.
    #[test]
    fn a_forward_mode_read_matches_a_central_difference() {
        let (f, df, k) = (1.10, 0.98, 1.13);
        let smile = FxVolSmile::from_quotes(0.10, 0.02, 0.004).expect("well formed");
        for convention in [DeltaConvention::Fwd, DeltaConvention::PaSpot] {
            let s = one_smile(convention, smile.clone());
            let h = 1e-6;
            // In a node vol: lane the call wing.
            let mut params: Vec<FirstOrderForward<f64>> = s
                .parameters()
                .iter()
                .copied()
                .map(FirstOrderForward::from)
                .collect();
            params[2] = FirstOrderForward::with_derivative(s.parameters()[2], 1.0);
            let view = s.view_with(&params).expect("same length");
            let ad = view
                .vol_at_strike(
                    d(2027, 1, 1),
                    k,
                    FirstOrderForward::from(f),
                    FirstOrderForward::from(df),
                )
                .expect("reads");
            let bumped = |by: f64| {
                let mut p = s.parameters().to_vec();
                p[2] += by;
                s.view_with(&p)
                    .expect("same length")
                    .vol_at_strike(d(2027, 1, 1), k, f, df)
                    .expect("reads")
            };
            let fd = (bumped(h) - bumped(-h)) / (2.0 * h);
            assert!(
                (ad.first_derivative() - fd).abs() < 1e-6,
                "{convention:?} node: {} vs {fd}",
                ad.first_derivative()
            );
            assert_eq!(ad.value(), bumped(0.0));
            // In the forward.
            let v = s.view::<FirstOrderForward<f64>>();
            let ad = v
                .vol_at_strike(
                    d(2027, 1, 1),
                    k,
                    FirstOrderForward::with_derivative(f, 1.0),
                    FirstOrderForward::from(df),
                )
                .expect("reads");
            let p = s.view::<f64>();
            let fd = (p.vol_at_strike(d(2027, 1, 1), k, f + h, df).expect("reads")
                - p.vol_at_strike(d(2027, 1, 1), k, f - h, df).expect("reads"))
                / (2.0 * h);
            assert!(
                (ad.first_derivative() - fd).abs() < 1e-6,
                "{convention:?} forward: {} vs {fd}",
                ad.first_derivative()
            );
            // In the discount factor.
            let ad = v
                .vol_at_strike(
                    d(2027, 1, 1),
                    k,
                    FirstOrderForward::from(f),
                    FirstOrderForward::with_derivative(df, 1.0),
                )
                .expect("reads");
            let fd = (p.vol_at_strike(d(2027, 1, 1), k, f, df + h).expect("reads")
                - p.vol_at_strike(d(2027, 1, 1), k, f, df - h).expect("reads"))
                / (2.0 * h);
            assert!(
                (ad.first_derivative() - fd).abs() < 1e-6,
                "{convention:?} df: {} vs {fd}",
                ad.first_derivative()
            );
        }
    }
    /// A delta at either end of its range has no strike: the unadjusted
    /// inversion refuses it rather than returning zero or infinity.
    #[test]
    fn a_delta_at_either_end_of_its_range_has_no_strike() {
        for convention in [DeltaConvention::Fwd, DeltaConvention::Spot] {
            for end in [0.0, 1.0] {
                for quote in [DeltaQuote::Put(end), DeltaQuote::Call(end)] {
                    let strike =
                        super::node_strike_in::<f64>(quote, 0.1, 1.1, 1.0, 1.0, convention);
                    assert!(
                        matches!(strike, Err(FxVolError::UnreachableDelta { .. })),
                        "{convention:?} {quote:?}: {strike:?}"
                    );
                }
            }
        }
    }
}
