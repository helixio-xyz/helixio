//! Closed-form option formulas.

use crate::core::scalar::Scalar;
use crate::core::vocabulary::impl_vocabulary;

/// A model that cannot price the inputs it was given.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum ModelError {
    /// A lognormal model was asked for a non-positive forward (or spot) or a
    /// negative strike.
    ///
    /// Not a degenerate case with an obvious answer: `ln(F/K)` is undefined
    /// here, and intrinsic value is a *different* model's answer rather than
    /// this one's. Reported so a caller reaches for [`bachelier`], which is
    /// defined on the whole line, instead of pricing through a fabrication.
    NotLognormal {
        /// The forward that has no lognormal price.
        forward: f64,
        /// The strike it was struck against.
        strike: f64,
    },
    /// The Barone-Adesi–Whaley critical price did not solve: the early-exercise
    /// boundary could not be bracketed or did not converge.
    CriticalPriceUnsolved,
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelError::NotLognormal { forward, strike } => write!(
                f,
                "a lognormal model has no price for forward {forward} and strike \
                 {strike}: both must be strictly positive"
            ),
            ModelError::CriticalPriceUnsolved => write!(
                f,
                "the Barone-Adesi-Whaley critical price did not solve for these inputs"
            ),
        }
    }
}

impl std::error::Error for ModelError {}

/// Which side of an option is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum OptionKind {
    /// The right to buy.
    Call,
    /// The right to sell.
    Put,
}

impl_vocabulary! {
    OptionKind, "option kind";
    Call => "call";
    Put  => "put";
}

impl OptionKind {
    /// `+1` for a call, `−1` for a put — the sign that turns one formula into
    /// the other rather than duplicating it.
    #[must_use]
    pub fn sign(self) -> f64 {
        match self {
            OptionKind::Call => 1.0,
            OptionKind::Put => -1.0,
        }
    }
}

/// The Black-76 forward-lognormal price, undiscounted.
///
/// `omega·[F·N(omega·d1) − K·N(omega·d2)]` with `omega` the option's sign, which
/// is why there is one body rather than a call formula and a put formula that
/// have to be kept in step.
///
/// A non-positive variance **is** a degenerate case with an obvious answer —
/// no optionality left means intrinsic value — and that is returned. So is a
/// zero strike, the limit of the formula: a call is worth the forward and a
/// put nothing (a 0% floor). A
/// non-positive forward or a negative strike is not: see
/// [`ModelError::NotLognormal`].
///
/// # Errors
/// [`ModelError::NotLognormal`] if the forward is not strictly positive or
/// the strike is negative.
pub fn black76<R: Scalar>(
    forward: R,
    strike: f64,
    vol: R,
    expiry: f64,
    kind: OptionKind,
) -> Result<R, ModelError> {
    let omega = kind.sign();
    if forward.value() <= 0.0 || strike < 0.0 {
        return Err(ModelError::NotLognormal {
            forward: forward.value(),
            strike,
        });
    }
    if strike == 0.0 {
        return Ok(match kind {
            OptionKind::Call => forward,
            OptionKind::Put => R::additive_identity(),
        });
    }
    // The vol is a market input and arrives in the mode; the strike and the
    // expiry are contract terms and stay passive.
    let sigma_sqrt_t = vol * expiry.max(0.0).sqrt();
    if sigma_sqrt_t.value() <= 0.0 {
        let intrinsic = (forward - strike) * omega;
        return Ok(intrinsic.max(&R::additive_identity()));
    }
    let d1 = (forward / strike).ln() / sigma_sqrt_t + sigma_sqrt_t * 0.5;
    let d2 = d1 - sigma_sqrt_t;
    Ok((forward * (d1 * omega).normal_cdf() - (d2 * omega).normal_cdf() * strike) * omega)
}

/// The Bachelier (normal) forward price, undiscounted.
///
/// `omega·(F − K)·N(omega·d) + sigma·sqrt(T)·phi(d)`. Unlike Black this is
/// defined for a negative forward and a negative strike, which is why a rates
/// desk reaches for it.
pub fn bachelier<R: Scalar>(forward: R, strike: f64, vol: R, expiry: f64, kind: OptionKind) -> R {
    let omega = kind.sign();
    let sigma_sqrt_t = vol * expiry.max(0.0).sqrt();
    let moneyness = forward - strike;
    if sigma_sqrt_t.value() <= 0.0 {
        return (moneyness * omega).max(&R::additive_identity());
    }
    let d = moneyness / sigma_sqrt_t;
    moneyness * (d * omega).normal_cdf() * omega + d.normal_density() * sigma_sqrt_t
}

/// An American option on a future priced by Barone-Adesi–Whaley, in parts.
///
/// `value = european + early_exercise`, and `critical` is the futures price
/// beyond which the option is exercised at once (`None` where early exercise
/// is never optimal and the value is the European one).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AmericanOnFuture<R> {
    /// The American value.
    pub value: R,
    /// The discounted European value.
    pub european: R,
    /// What the right to exercise early adds.
    pub early_exercise: R,
    /// The critical futures price, where one applies.
    pub critical: Option<f64>,
}

/// The Barone-Adesi–Whaley quadratic approximation to an American
/// option on a future: zero cost of carry, the premium paid up front and
/// discounted by `discount` (the discount factor to expiry, `e^{−rT}`).
///
/// With `r = −ln(discount)/T`, `M = 2r/σ²` and `κ = 1 − discount`, the call's
/// exponent is `q₂ = (1 + √(1 + 4M/κ))/2` and the put's `q₁ = (1 − √(1 +
/// 4M/κ))/2`. The critical price `F*` solves value matching,
/// `F* − K = c(F*) + (1 − discount·N(d₁(F*)))·F*/q₂` for a call (its mirror
/// for a put), and below it the value is
/// `c(F) + (F/F*)^{q₂}·(F* − K − c(F*))`; beyond it, the intrinsic value.
///
/// **The early-exercise term is written in its value-matching form**, which
/// at the root equals the textbook `(F*/q₂)(1 − discount·N(d₁(F*)))` and is
/// stationary in `F*` there (setting its derivative in `F*` to zero is exactly
/// smooth pasting). So the critical price is solved on passive values, and
/// enters the mode carrying its implicit slope `∂F*/∂θ = −g_θ/g_F*` from one
/// Newton step on value matching `g` — its value pinned to the passive root.
/// To first order the slope is multiplied by the zero `∂V/∂F*` and changes
/// nothing; to second order it supplies the `∂²V/∂θ∂F*·∂F*/∂θ` terms, so
/// volga and the vol–discount cross-gamma are whole. (`∂²F*/∂θ²` is again
/// multiplied by the zero and is not needed.)
///
/// A non-positive rate (`discount ≥ 1`) makes early exercise never optimal,
/// and the value is the European one.
///
/// # Errors
/// [`ModelError::NotLognormal`] for a non-positive forward or a negative
/// strike; [`ModelError::CriticalPriceUnsolved`] if the boundary does not solve.
pub(crate) fn barone_adesi_whaley_on_future<R: Scalar>(
    forward: R,
    strike: f64,
    vol: R,
    expiry: f64,
    discount: R,
    kind: OptionKind,
) -> Result<AmericanOnFuture<R>, ModelError> {
    // A future costs nothing to carry: its spot is its forward.
    barone_adesi_whaley(forward, forward, strike, vol, expiry, discount, kind)
}

/// The Barone-Adesi–Whaley approximation to an American option on an asset
/// with a cost of carry `b`, read off its spot `S` and forward `F = S·e^{bT}`:
/// the premium paid up front and discounted by `discount` (`e^{−rT}`).
///
/// With `M = 2r/σ²`, `N = 2b/σ²` and `κ = 1 − discount`, the exponents are
/// How far the carry factor `e^{−qT}` must sit from one before the yield is
/// read as having a sign.
const YIELD_SIGN_TOLERANCE: f64 = 1e-12;

/// `q = (−(N − 1) ± √((N − 1)² + 4M/κ))/2`, `+` for a call and `−` for a put.
/// The critical spot `S*` solves value matching `ω(S* − K) = v(S*) +
/// ω(1 − e^{(b−r)T}·N(ω·d₁(S*)))·S*/q`, and short of it the value is
/// `v(S) + (S/S*)^q·(ω(S* − K) − v(S*))`; beyond it, the intrinsic value. A
/// future (`S = F`, `b = 0`) is the case [`barone_adesi_whaley_on_future`]
/// names; the boundary carries its implicit slope into the mode as there.
///
/// Early exercise never pays a call on an asset yielding nothing or less at a
/// rate of zero or more (`q ≤ 0 ≤ r`), nor a put on an asset yielding nothing
/// or more at a rate of zero or less (`r ≤ 0 ≤ q`); the value is then the
/// European one. A call at a negative rate is exercised early even with no
/// dividend, because the strike paid later costs more.
///
/// With the rate and the yield both negative the exercise region is no longer
/// one-sided and the mode does not describe it; the value is then the larger
/// of the European and the intrinsic, a lower bound.
///
/// # Errors
/// [`ModelError::NotLognormal`] for a non-positive spot or forward or a
/// negative strike; [`ModelError::CriticalPriceUnsolved`] if the boundary does not solve.
pub(crate) fn barone_adesi_whaley<R: Scalar>(
    spot: R,
    forward: R,
    strike: f64,
    vol: R,
    expiry: f64,
    discount: R,
    kind: OptionKind,
) -> Result<AmericanOnFuture<R>, ModelError> {
    if spot.value() <= 0.0 {
        return Err(ModelError::NotLognormal {
            forward: spot.value(),
            strike,
        });
    }
    let european = black76(forward, strike, vol, expiry, kind)? * discount;
    let intrinsic = ((spot - strike) * kind.sign()).max(&R::additive_identity());
    let sigma_sqrt_t = vol.value() * expiry.max(0.0).sqrt();
    // A zero strike has no boundary to solve: the put is worthless and the
    // call is worth exercising now, so the larger of the two is the value.
    if expiry <= 0.0 || sigma_sqrt_t <= 0.0 || strike == 0.0 {
        let value = if intrinsic.value() > european.value() {
            intrinsic
        } else {
            european
        };
        return Ok(AmericanOnFuture {
            value,
            european,
            early_exercise: value - european,
            critical: None,
        });
    }
    let growth = forward / spot;
    let carry = discount * growth;
    // The signs of the rate `r` and of the asset's yield `q = r − b`, read off
    // the discount factor and the carry factor `e^{−qT}`. The yield's sign is
    // read with a tolerance: a forward built as `spot / discount` states
    // `q = 0` only to rounding.
    let (rate_negative, rate_positive) = (discount.value() > 1.0, discount.value() < 1.0);
    let yield_negative = carry.value() > 1.0 + YIELD_SIGN_TOLERANCE;
    let yield_positive = carry.value() < 1.0 - YIELD_SIGN_TOLERANCE;
    let never = match kind {
        OptionKind::Call => !rate_negative && !yield_positive,
        OptionKind::Put => !rate_positive && !yield_negative,
    };
    if never {
        return Ok(AmericanOnFuture {
            value: european,
            european,
            early_exercise: R::additive_identity(),
            critical: None,
        });
    }
    if rate_negative && yield_negative {
        let value = if intrinsic.value() > european.value() {
            intrinsic
        } else {
            european
        };
        return Ok(AmericanOnFuture {
            value,
            european,
            early_exercise: value - european,
            critical: None,
        });
    }
    // The exponent in the mode: a function of the rate, the carry and the vol.
    let kappa = R::multiplicative_identity() - discount;
    let variance = vol * vol;
    let rate_time = -discount.ln();
    let m = rate_time / expiry * 2.0 / variance;
    let n_less_one = growth.ln() / expiry * 2.0 / variance - 1.0;
    // `4M/κ`, with `rT/(1 − e^{−rT}) → 1 + rT/2` where the rate vanishes.
    let four_m_over_kappa = if rate_time.value().abs() < 1e-8 {
        (rate_time * 0.5 + 1.0) * (8.0 / expiry) / variance
    } else {
        m * 4.0 / kappa
    };
    let root = (n_less_one * n_less_one + four_m_over_kappa).sqrt();
    let q = match kind {
        OptionKind::Call => (root - n_less_one) * 0.5,
        OptionKind::Put => (-n_less_one - root) * 0.5,
    };
    let critical = critical_price(
        strike,
        vol.value(),
        expiry,
        discount.value(),
        growth.value(),
        q.value(),
        kind,
    )?;
    let exercised_now = match kind {
        OptionKind::Call => spot.value() >= critical,
        OptionKind::Put => spot.value() <= critical,
    };
    let value = if exercised_now {
        (spot - strike) * kind.sign()
    } else {
        let (g, slope) = value_matching(critical, strike, vol, expiry, discount, growth, q, kind);
        let step = -g / slope;
        let boundary = R::from(critical) + (step - R::from(step.value()));
        let at_critical = black76(boundary * growth, strike, vol, expiry, kind)? * discount;
        let premium_at_critical = (boundary - strike) * kind.sign() - at_critical;
        european + (q * (spot / boundary).ln()).exponential() * premium_at_critical
    };
    Ok(AmericanOnFuture {
        value,
        european,
        early_exercise: value - european,
        critical: Some(critical),
    })
}

/// Value matching `g(S) = ω(S − K) − v(S) − ω(1 − carry·N(ω·d₁(S)))·S/q`
/// at the spot `s` — zero at the critical price — and its slope in `s`, in
/// the mode the vol, the discount, the forward's `growth` over spot
/// (`e^{bT}`) and the exponent carry; `carry = discount·growth`.
#[allow(clippy::too_many_arguments)]
fn value_matching<R: Scalar>(
    s: f64,
    strike: f64,
    vol: R,
    expiry: f64,
    discount: R,
    growth: R,
    q: R,
    kind: OptionKind,
) -> (R, R) {
    let omega = kind.sign();
    let sigma_sqrt_t = vol * expiry.sqrt();
    let forward = growth * s;
    let d1 = (sigma_sqrt_t * sigma_sqrt_t * 0.5 + (forward / strike).ln()) / sigma_sqrt_t;
    let d2 = d1 - sigma_sqrt_t;
    let n1 = (d1 * omega).normal_cdf();
    let v = discount * omega * (n1 * forward - (d2 * omega).normal_cdf() * strike);
    let carry = discount * growth;
    let tail = R::multiplicative_identity() - carry * n1;
    let value = R::from(omega * (s - strike)) - v - tail * omega * s / q;
    let slope = R::from(omega) - carry * omega * n1 - tail * omega / q
        + carry * d1.normal_density() / (q * sigma_sqrt_t);
    (value, slope)
}

/// The Barone-Adesi–Whaley critical spot, on passive values: value matching
/// solved by Newton safeguarded by a bracket — `(K, ∞)` for a call, `(0, K)`
/// for a put — widened until it brackets.
fn critical_price(
    strike: f64,
    vol: f64,
    expiry: f64,
    discount: f64,
    growth: f64,
    q: f64,
    kind: OptionKind,
) -> Result<f64, ModelError> {
    use crate::core::solve::{SolveTolerance, newton_bracketed};
    let omega = kind.sign();
    let sigma_sqrt_t = vol * expiry.sqrt();
    let g = |s: f64| value_matching(s, strike, vol, expiry, discount, growth, q, kind);
    // The perpetual boundary K/(1 − 1/q), and the paper's seed towards it.
    let perpetual = strike / (1.0 - 1.0 / q);
    let h = -2.0 * sigma_sqrt_t * strike / (omega * (perpetual - strike));
    let seed = strike + (perpetual - strike) * (1.0 - h.exp());
    let (lo, hi) = match kind {
        OptionKind::Call => {
            let mut hi = perpetual.max(strike * 2.0);
            for _ in 0..64 {
                if g(hi).0 > 0.0 {
                    break;
                }
                hi *= 2.0;
            }
            (strike, hi)
        }
        OptionKind::Put => {
            let mut lo = perpetual.min(strike * 0.5);
            for _ in 0..64 {
                if g(lo).0 > 0.0 {
                    break;
                }
                lo *= 0.5;
            }
            (lo, strike)
        }
    };
    let tolerance = SolveTolerance {
        residual: 0.0,
        step: 1e-15,
    };
    newton_bracketed(g, lo, hi, seed, 0.0, tolerance, 200)
        .map(|solved| solved.value)
        .map_err(|_| ModelError::CriticalPriceUnsolved)
}

/// Which side a single barrier sits on and whether touching it brings the
/// option in or knocks it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BarrierKind {
    /// Comes alive if the spot falls to the barrier.
    DownIn,
    /// Dies if the spot falls to the barrier.
    DownOut,
    /// Comes alive if the spot rises to the barrier.
    UpIn,
    /// Dies if the spot rises to the barrier.
    UpOut,
}

impl_vocabulary! {
    BarrierKind, "barrier kind";
    DownIn  => "down_in";
    DownOut => "down_out";
    UpIn    => "up_in";
    UpOut   => "up_out";
}

impl BarrierKind {
    /// Whether the barrier sits below the spot.
    #[must_use]
    pub fn is_down(self) -> bool {
        matches!(self, BarrierKind::DownIn | BarrierKind::DownOut)
    }
}

/// A continuously monitored single-barrier European on a zero-dividend
/// lognormal spot: the Reiner-Rubinstein closed form, as Haug states it,
/// term for term. `discount` is the risk-free discount factor to
/// expiry and `expiry` the vol's year fraction to it; the rate is the one
/// that makes the two agree, `r = −ln P / τ`. A knock-in's `rebate` is paid
/// at expiry if it never knocks in, a knock-out's when it is hit. The spot
/// is assumed on the live side of the barrier and the variance positive.
#[allow(clippy::too_many_arguments, clippy::many_single_char_names)]
#[must_use]
pub fn barrier_option<R: Scalar>(
    spot: R,
    strike: f64,
    barrier: f64,
    rebate: f64,
    discount: R,
    vol: R,
    expiry: f64,
    kind: OptionKind,
    barrier_kind: BarrierKind,
) -> R {
    barrier_with_carry(
        spot,
        strike,
        barrier,
        rebate,
        discount,
        0.,
        vol,
        expiry,
        kind,
        barrier_kind,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn barrier_with_carry<R: Scalar>(
    spot: R,
    strike: f64,
    barrier: f64,
    rebate: f64,
    discount: R,
    yield_rate: f64,
    vol: R,
    expiry: f64,
    kind: OptionKind,
    barrier_kind: BarrierKind,
) -> R {
    let zero = R::additive_identity();
    let sd = vol * expiry.sqrt();
    let rate = -discount.ln() / expiry;
    let prepaid = spot * (-yield_rate * expiry).exp();
    let mu = (rate - yield_rate) / (vol * vol) - 0.5;
    let mu_sigma = (mu + 1.0) * sd;
    let n = |x: R| x.normal_cdf();
    // `x^e` for a positive base, as `exp(e·ln x)` so the exponent may be live.
    let pow = |base: R, e: R| (base.ln() * e).exponential();
    // A product whose normal term vanished is zero, even where the other
    // factor overflows.
    let guarded = |p: R, nn: R| if nn.value() == 0.0 { zero } else { p * nn };
    let h = R::from(barrier);
    let hs = h / spot;
    let a = |phi: f64| {
        let x1 = (spot / strike).ln() / sd + mu_sigma;
        (prepaid * n(x1 * phi) - discount * strike * n((x1 - sd) * phi)) * phi
    };
    let b = |phi: f64| {
        let x2 = (spot / h).ln() / sd + mu_sigma;
        (prepaid * n(x2 * phi) - discount * strike * n((x2 - sd) * phi)) * phi
    };
    let c = |eta: f64, phi: f64| {
        let pow0 = pow(hs, mu * 2.0);
        let y1 = (h * hs / strike).ln() / sd + mu_sigma;
        (prepaid * guarded(pow0 * hs * hs, n(y1 * eta))
            - discount * strike * guarded(pow0, n((y1 - sd) * eta)))
            * phi
    };
    let d = |eta: f64, phi: f64| {
        let pow0 = pow(hs, mu * 2.0);
        let y2 = hs.ln() / sd + mu_sigma;
        (prepaid * guarded(pow0 * hs * hs, n(y2 * eta))
            - discount * strike * guarded(pow0, n((y2 - sd) * eta)))
            * phi
    };
    let e = |eta: f64| {
        if rebate <= 0.0 {
            return zero;
        }
        let pow0 = pow(hs, mu * 2.0);
        let x2 = (spot / h).ln() / sd + mu_sigma;
        let y2 = hs.ln() / sd + mu_sigma;
        discount * rebate * (n((x2 - sd) * eta) - guarded(pow0, n((y2 - sd) * eta)))
    };
    let f = |eta: f64| {
        if rebate <= 0.0 {
            return zero;
        }
        let lambda = (mu * mu + rate * 2.0 / (vol * vol)).sqrt();
        let z = hs.ln() / sd + lambda * sd;
        (guarded(pow(hs, mu + lambda), n(z * eta))
            + guarded(pow(hs, mu - lambda), n((z - lambda * sd * 2.0) * eta)))
            * rebate
    };
    let above = strike >= barrier;
    match (kind, barrier_kind) {
        (OptionKind::Call, BarrierKind::DownIn) if above => c(1.0, 1.0) + e(1.0),
        (OptionKind::Call, BarrierKind::DownIn) => a(1.0) - b(1.0) + d(1.0, 1.0) + e(1.0),
        (OptionKind::Call, BarrierKind::UpIn) if above => a(1.0) + e(-1.0),
        (OptionKind::Call, BarrierKind::UpIn) => b(1.0) - c(-1.0, 1.0) + d(-1.0, 1.0) + e(-1.0),
        (OptionKind::Call, BarrierKind::DownOut) if above => a(1.0) - c(1.0, 1.0) + f(1.0),
        (OptionKind::Call, BarrierKind::DownOut) => b(1.0) - d(1.0, 1.0) + f(1.0),
        (OptionKind::Call, BarrierKind::UpOut) if above => f(-1.0),
        (OptionKind::Call, BarrierKind::UpOut) => {
            a(1.0) - b(1.0) + c(-1.0, 1.0) - d(-1.0, 1.0) + f(-1.0)
        }
        (OptionKind::Put, BarrierKind::DownIn) if above => {
            b(-1.0) - c(1.0, -1.0) + d(1.0, -1.0) + e(1.0)
        }
        (OptionKind::Put, BarrierKind::DownIn) => a(-1.0) + e(1.0),
        (OptionKind::Put, BarrierKind::UpIn) if above => {
            a(-1.0) - b(-1.0) + d(-1.0, -1.0) + e(-1.0)
        }
        (OptionKind::Put, BarrierKind::UpIn) => c(-1.0, -1.0) + e(-1.0),
        (OptionKind::Put, BarrierKind::DownOut) if above => {
            a(-1.0) - b(-1.0) + c(1.0, -1.0) - d(1.0, -1.0) + f(1.0)
        }
        (OptionKind::Put, BarrierKind::DownOut) => f(1.0),
        (OptionKind::Put, BarrierKind::UpOut) if above => b(-1.0) - d(-1.0, -1.0) + f(-1.0),
        (OptionKind::Put, BarrierKind::UpOut) => a(-1.0) - c(-1.0, -1.0) + f(-1.0),
    }
}

/// The Black-76 volatility implying `price`, by bracketed Newton.
///
/// **A passive kernel.** An implied volatility is a quoting convention — a
/// number read off a price — not a differentiable market input, so this takes
/// and returns plain `f64` and there is no mode for it to record into. A caller
/// that wants a price carrying sensitivities prices *forward* through
/// [`black76`] in the mode it cares about; a caller that wants the vol a price
/// implies gets a number.
///
/// Returns `None` when the price is outside the bounds the formula can
/// reproduce, rather than a volatility that does not imply it.
#[must_use]
pub fn black76_implied_vol(
    price: f64,
    forward: f64,
    strike: f64,
    expiry: f64,
    kind: OptionKind,
) -> Option<f64> {
    if expiry <= 0.0 || strike <= 0.0 || forward <= 0.0 {
        return None;
    }
    let intrinsic = (kind.sign() * (forward - strike)).max(0.0);
    let upper_bound = match kind {
        OptionKind::Call => forward,
        OptionKind::Put => strike,
    };
    if price < intrinsic - 1e-12 || price > upper_bound + 1e-12 {
        return None;
    }
    // Newton on the analytic vega `F·φ(d₁)·√T`, safeguarded by the bracket,
    // from the at-the-money guess `√(2π/T)·P/F`. The inputs were validated
    // above, so the formula cannot fail inside the objective.
    let (lo, hi) = (1e-9_f64, 5.0_f64);
    let sqrt_t = expiry.sqrt();
    let price_and_vega = |v: f64| -> (f64, f64) {
        let p: f64 = black76(forward, strike, v, expiry, kind).unwrap_or(f64::NAN);
        let d1 = ((forward / strike).ln() + 0.5 * v * v * expiry) / (v * sqrt_t);
        (p, forward * crate::qad::Real::normal_density(&d1) * sqrt_t)
    };
    let x0 = ((2.0 * std::f64::consts::PI / expiry).sqrt() * price / forward).clamp(lo, hi);
    crate::core::solve::newton_bracketed(
        price_and_vega,
        lo,
        hi,
        x0,
        price,
        crate::core::solve::SolveTolerance::default(),
        100,
    )
    .ok()
    .map(|solved| solved.value)
}

#[cfg(test)]
mod tests {
    use super::{
        AmericanOnFuture, ModelError, OptionKind, bachelier, barone_adesi_whaley,
        barone_adesi_whaley_on_future, black76, black76_implied_vol,
    };
    use crate::qad::{Adjoint, FirstOrderForward, Tape};

    const F: f64 = 0.0325;
    const K: f64 = 0.0300;
    const VOL: f64 = 0.28;
    const T: f64 = 2.5;

    /// Put-call parity is the identity every lognormal formula must satisfy:
    /// `C − P = F − K`. It catches a sign or a `d2` slip that a spot value
    /// would not.
    #[test]
    fn black_satisfies_put_call_parity() {
        let c: f64 = black76(F, K, VOL, T, OptionKind::Call).expect("lognormal");
        let p: f64 = black76(F, K, VOL, T, OptionKind::Put).expect("lognormal");
        assert!((c - p - (F - K)).abs() < 1e-14, "{c} − {p} != {} ", F - K);
    }

    #[test]
    fn bachelier_satisfies_put_call_parity() {
        let c: f64 = bachelier(F, K, 0.01, T, OptionKind::Call);
        let p: f64 = bachelier(F, K, 0.01, T, OptionKind::Put);
        assert!((c - p - (F - K)).abs() < 1e-14);
    }

    /// Bachelier prices a negative forward, which is why a rates desk has it —
    /// and Black says it cannot rather than returning a number.
    #[test]
    fn a_negative_forward_is_bacheliers_business_and_not_blacks() {
        let c: f64 = bachelier(-0.004, -0.002, 0.01, T, OptionKind::Call);
        assert!(c > 0.0 && c.is_finite(), "{c}");

        // `ln(F/K)` is undefined here. Intrinsic value would be a *different*
        // model's answer, so reporting is the only honest one.
        let err = black76::<f64>(-0.004, 0.002, VOL, T, OptionKind::Call)
            .expect_err("no lognormal price");
        assert!(matches!(err, ModelError::NotLognormal { .. }));
        assert!(err.to_string().contains("-0.004"));
        assert!(black76::<f64>(F, -0.002, VOL, T, OptionKind::Call).is_err());
    }

    /// A zero strike is the formula's limit, not a refusal: a 0% floor is
    /// worthless, its cap the forward.
    #[test]
    fn a_zero_strike_is_the_limit() {
        let put: f64 = black76(F, 0.0, VOL, T, OptionKind::Put).expect("lognormal");
        let call: f64 = black76(F, 0.0, VOL, T, OptionKind::Call).expect("lognormal");
        assert_eq!(put, 0.0);
        assert_eq!(call, F);
        // And the limit it is: a tiny strike reads within a hair of it.
        let near: f64 = black76(F, 1e-12, VOL, T, OptionKind::Call).expect("lognormal");
        assert!((near - F).abs() < 1e-11);
    }

    /// No optionality left is intrinsic value, not a division by zero.
    #[test]
    fn zero_variance_is_intrinsic() {
        for (f, k, expected) in [(F, K, F - K), (K, F, 0.0)] {
            let c: f64 = black76(f, k, 0.0, T, OptionKind::Call).expect("lognormal");
            assert!((c - expected).abs() < 1e-15, "{c} vs {expected}");
            let n: f64 = bachelier(f, k, VOL, 0.0, OptionKind::Call);
            assert!((n - expected).abs() < 1e-15, "{n} vs {expected}");
        }
    }

    /// The delta the mode computes is the delta the formula implies. This is
    /// the reason no greek is hand-written: `N(d1)` is already in the price.
    #[test]
    fn the_mode_computes_the_delta_the_formula_implies() {
        let seeded = FirstOrderForward::with_derivative(F, 1.0);
        let priced: FirstOrderForward<f64> =
            black76(seeded, K, FirstOrderForward::from(VOL), T, OptionKind::Call)
                .expect("lognormal");

        let sigma_sqrt_t = VOL * T.sqrt();
        let d1 = (F / K).ln() / sigma_sqrt_t + 0.5 * sigma_sqrt_t;
        let closed_form_delta = crate::qad::special::normal_cdf(d1);
        assert!(
            (priced.first_derivative() - closed_form_delta).abs() < 1e-12,
            "{} vs {closed_form_delta}",
            priced.first_derivative()
        );

        // And against a central difference, so the closed form is checked too.
        let h = 1e-7;
        let up: f64 = black76(F + h, K, VOL, T, OptionKind::Call).expect("lognormal");
        let down: f64 = black76(F - h, K, VOL, T, OptionKind::Call).expect("lognormal");
        let fd = (up - down) / (2.0 * h);
        assert!((priced.first_derivative() - fd).abs() / fd.abs() < 1e-6);
    }

    #[test]
    fn one_formula_serves_every_mode() {
        let passive: f64 = black76(F, K, VOL, T, OptionKind::Call).expect("lognormal");
        let mut tape = Tape::<f64>::empty();
        let reverse = {
            let _rec = tape.record();
            black76(Adjoint::from(F), K, Adjoint::from(VOL), T, OptionKind::Call)
                .expect("lognormal")
                .value()
        };
        let forward = black76(
            FirstOrderForward::from(F),
            K,
            FirstOrderForward::from(VOL),
            T,
            OptionKind::Call,
        )
        .expect("lognormal")
        .value();
        assert_eq!(passive, reverse);
        assert_eq!(passive, forward);
    }

    /// The implied-vol solve round-trips: the vol it returns reprices the price
    /// it was given.
    #[test]
    fn the_implied_vol_solve_round_trips() {
        for kind in [OptionKind::Call, OptionKind::Put] {
            let price: f64 = black76(F, K, VOL, T, kind).expect("lognormal");
            let implied = black76_implied_vol(price, F, K, T, kind).expect("within bounds");
            assert!((implied - VOL).abs() < 1e-8, "{implied} vs {VOL}");
        }
    }

    /// A price no volatility can produce is reported, not answered with one.
    #[test]
    fn an_unreachable_price_has_no_implied_vol() {
        // Above the undiscounted forward: no lognormal call is worth that.
        assert!(black76_implied_vol(F * 1.5, F, K, T, OptionKind::Call).is_none());
        // Below intrinsic.
        assert!(black76_implied_vol(0.0, F, K, T, OptionKind::Call).is_none());
        // No expiry to imply anything from.
        assert!(black76_implied_vol(0.001, F, K, 0.0, OptionKind::Call).is_none());
    }
    // --- Barone-Adesi–Whaley with a cost of carry ----------------------------

    /// An American option on a Cox-Ross-Rubinstein tree: rate `r`, carry `b`.
    fn crr(s: f64, k: f64, r: f64, b: f64, vol: f64, t: f64, kind: OptionKind) -> f64 {
        let steps = 4000;
        let dt = t / f64::from(steps);
        let (u, df) = ((vol * dt.sqrt()).exp(), (-r * dt).exp());
        let p = ((b * dt).exp() - 1.0 / u) / (u - 1.0 / u);
        let payoff = |x: f64| ((x - k) * kind.sign()).max(0.0);
        let mut v: Vec<f64> = (0..=steps)
            .map(|j| payoff(s * u.powi(2 * j - steps)))
            .collect();
        for n in (0..steps).rev() {
            for j in 0..=n {
                let i = usize::try_from(j).expect("a node index");
                let held = df * (p * v[i + 1] + (1.0 - p) * v[i]);
                v[i] = held.max(payoff(s * u.powi(2 * j - n)));
            }
        }
        v[0]
    }

    /// A call on a dividend payer and a put on a non-payer, against a tree:
    /// within the approximation's known error, and above the European.
    #[test]
    fn the_carry_form_agrees_with_a_tree() {
        let (s, t, vol): (f64, f64, f64) = (100.0, 1.0, 0.25);
        for (k, r, b, kind) in [
            (100.0_f64, 0.05_f64, 0.05_f64 - 0.06, OptionKind::Call),
            (90.0, 0.05, 0.05 - 0.06, OptionKind::Call),
            (100.0, 0.06, 0.06, OptionKind::Put),
            (110.0, 0.06, 0.06, OptionKind::Put),
            (100.0, 0.04, 0.04 - 0.02, OptionKind::Put),
        ] {
            let f = s * (b * t).exp();
            let a = barone_adesi_whaley(s, f, k, vol, t, (-r * t).exp(), kind).expect("lognormal");
            let tree = crr(s, k, r, b, vol, t, kind);
            assert!(a.early_exercise > 0.0, "{kind:?} {k}: {a:?}");
            assert!(
                (a.value - tree).abs() < 0.06,
                "{kind:?} {k} r {r} b {b}: BAW {} vs tree {tree}",
                a.value
            );
        }
        // No dividend: the call is never exercised early.
        let a = barone_adesi_whaley(
            s,
            s * 0.05_f64.exp(),
            100.0,
            vol,
            t,
            (-0.05_f64).exp(),
            OptionKind::Call,
        )
        .expect("lognormal");
        assert_eq!((a.value, a.critical), (a.european, None));
    }

    /// A call at a negative rate, and at a zero rate on a dividend payer, is
    /// exercised early. The oracle is a binomial tree; the approximation sits
    /// within its known error of it. The put on a non-payer at a rate of zero
    /// or less is the European one.
    #[test]
    fn a_call_at_a_rate_of_zero_or_less_agrees_with_a_tree() {
        let (s, t, vol): (f64, f64, f64) = (100.0, 1.0, 0.25);
        for (k, r, b) in [
            (100.0_f64, -0.03_f64, -0.03_f64),
            (80.0, -0.03, -0.03),
            (60.0, -0.01, -0.01),
            (90.0, -0.02, -0.02 - 0.03),
            (100.0, 0.0, -0.04),
            (80.0, 0.0, -0.04),
        ] {
            let (f, df) = (s * (b * t).exp(), (-r * t).exp());
            let a = barone_adesi_whaley(s, f, k, vol, t, df, OptionKind::Call).expect("lognormal");
            let tree = crr(s, k, r, b, vol, t, OptionKind::Call);
            assert!(a.early_exercise > 0.0, "{k} r {r} b {b}: {a:?}");
            // In the money the approximation is coarser than at the money; it
            // still recovers most of the premium the European value misses.
            assert!(
                (a.value - tree).abs() < 0.15
                    && (a.value - tree).abs() <= 0.25 * (tree - a.european),
                "{k} r {r} b {b}: BAW {} vs tree {tree}",
                a.value
            );
            if b == r {
                let put =
                    barone_adesi_whaley(s, f, k, vol, t, df, OptionKind::Put).expect("lognormal");
                assert_eq!((put.value, put.critical), (put.european, None));
            }
        }
    }

    /// No American option is worth less than exercising it now or than its
    /// European twin, whatever the signs of the rate and the yield.
    #[test]
    fn the_value_is_never_below_intrinsic_or_the_european() {
        for r in [-0.03_f64, -0.001, 0.0, 0.001, 0.05] {
            for q in [-0.02_f64, 0.0, 0.03] {
                for vol in [0.05_f64, 0.2, 0.6] {
                    for t in [1.0 / 12.0, 1.0, 5.0_f64] {
                        for s in [60.0_f64, 90.0, 100.0, 110.0, 160.0] {
                            for kind in [OptionKind::Call, OptionKind::Put] {
                                let (f, df) = (s * ((r - q) * t).exp(), (-r * t).exp());
                                let a = barone_adesi_whaley(s, f, 100.0, vol, t, df, kind)
                                    .unwrap_or_else(|e| {
                                        panic!("r {r} q {q} vol {vol} t {t} s {s} {kind:?}: {e:?}")
                                    });
                                let intrinsic = ((s - 100.0) * kind.sign()).max(0.0);
                                assert!(
                                    a.value >= intrinsic - 1e-9 && a.value >= a.european - 1e-9,
                                    "r {r} q {q} vol {vol} t {t} s {s} {kind:?}: {a:?} vs {intrinsic}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// A forward built as `spot / discount` states a yield of zero only to
    /// rounding. The call on it is still the European one at a positive rate,
    /// and the put still prices, at every input.
    #[test]
    fn a_forward_built_from_the_discount_factor_reads_as_no_yield() {
        let mut cases = 0;
        for i in 0..40 {
            let r = 0.0005 + 0.0021 * f64::from(i);
            for j in 0..8 {
                let t = 0.02 + 0.37 * f64::from(j) * f64::from(j);
                for vol in [0.01_f64, 0.05, 0.2, 0.8] {
                    for s in [35.0_f64, 80.0, 99.5, 100.0, 123.0] {
                        let df = (-r * t).exp();
                        let f = s / df;
                        let call = barone_adesi_whaley(s, f, 100.0, vol, t, df, OptionKind::Call)
                            .unwrap_or_else(|e| panic!("call r {r} t {t} vol {vol} s {s}: {e:?}"));
                        assert_eq!((call.value, call.critical), (call.european, None));
                        let put = barone_adesi_whaley(s, f, 100.0, vol, t, df, OptionKind::Put)
                            .unwrap_or_else(|e| panic!("put r {r} t {t} vol {vol} s {s}: {e:?}"));
                        assert!(put.value >= put.european - 1e-12 && put.value >= 100.0 - s - 1e-9);
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 6400);
    }

    /// Spot and forward derivatives through the mode agree with bumps.
    #[test]
    fn the_carry_form_derivatives_agree_with_bumps() {
        let (k, vol, t, df) = (100.0, 0.25, 1.0, (-0.05_f64).exp());
        let (s, f) = (100.0, 100.0 * (-0.01_f64).exp());
        for kind in [OptionKind::Call, OptionKind::Put] {
            let value = |s: f64, f: f64| {
                barone_adesi_whaley(s, f, k, vol, t, df, kind)
                    .expect("lognormal")
                    .value
            };
            for (i, dir) in [[1.0, 0.0], [0.0, 1.0]].iter().enumerate() {
                let ad = barone_adesi_whaley(
                    FirstOrderForward::with_derivative(s, dir[0]),
                    FirstOrderForward::with_derivative(f, dir[1]),
                    k,
                    FirstOrderForward::with_derivative(vol, 0.0),
                    t,
                    FirstOrderForward::with_derivative(df, 0.0),
                    kind,
                )
                .expect("lognormal")
                .value
                .first_derivative();
                let h = 1e-5;
                let fd = if i == 0 {
                    (value(s + h, f) - value(s - h, f)) / (2.0 * h)
                } else {
                    (value(s, f + h) - value(s, f - h)) / (2.0 * h)
                };
                assert!(
                    (ad - fd).abs() <= 1e-6 * fd.abs().max(1.0),
                    "{kind:?} {i}: {ad} vs {fd}"
                );
            }
        }
    }

    // --- Barone-Adesi–Whaley on a future ------------------------------------

    fn baw(f: f64, k: f64, vol: f64, t: f64, df: f64, kind: OptionKind) -> AmericanOnFuture<f64> {
        barone_adesi_whaley_on_future(f, k, vol, t, df, kind).expect("lognormal")
    }

    /// Across a strike ladder from deep in to deep out of the money, the
    /// American value is never below the European value or the intrinsic.
    #[test]
    fn the_american_value_bounds_hold() {
        let (f, vol, t, df) = (110.0, 0.06, 0.5, (-0.04_f64 * 0.5).exp());
        for k in (80..=140).map(f64::from) {
            for kind in [OptionKind::Call, OptionKind::Put] {
                let a = baw(f, k, vol, t, df, kind);
                let intrinsic = ((f - k) * kind.sign()).max(0.0);
                assert!(a.value >= a.european - 1e-13, "{kind:?} {k}");
                assert!(a.value >= intrinsic - 1e-13, "{kind:?} {k}");
                assert!((a.value - a.european - a.early_exercise).abs() < 1e-13);
            }
        }
    }

    /// Deep in the money with a positive rate, the right to exercise early
    /// is worth something.
    #[test]
    fn deep_in_the_money_the_early_exercise_premium_is_positive() {
        let a = baw(100.0, 130.0, 0.05, 1.0, (-0.05_f64).exp(), OptionKind::Put);
        assert!(a.early_exercise > 1e-3, "{a:?}");
        assert!(a.critical.is_some_and(|c| c < 130.0));
    }

    /// At a non-positive rate early exercise is never optimal.
    #[test]
    fn at_a_non_positive_rate_american_equals_european() {
        for df in [1.0, 1.002] {
            for kind in [OptionKind::Call, OptionKind::Put] {
                let a = baw(110.0, 120.0, 0.06, 0.75, df, kind);
                assert_eq!(a.value, a.european);
                assert!(a.critical.is_none());
            }
        }
    }

    /// The boundary solves value matching and, through the value-matching
    /// form, smooth pasting: at the critical price the value is the intrinsic
    /// and its slope is one in magnitude.
    #[test]
    fn the_boundary_matches_value_and_slope() {
        let (k, vol, t, df) = (112.0, 0.07, 0.6, (-0.045_f64 * 0.6).exp());
        for kind in [OptionKind::Call, OptionKind::Put] {
            let c = baw(110.0, k, vol, t, df, kind)
                .critical
                .expect("a boundary");
            let below = c - kind.sign() * 1e-6;
            let a = baw(below, k, vol, t, df, kind).value;
            let intrinsic = (below - k) * kind.sign();
            assert!((a - intrinsic).abs() < 1e-9, "{kind:?}: {a} vs {intrinsic}");
            let h = 1e-4;
            let slope = (baw(c - kind.sign() * h, k, vol, t, df, kind).value
                - baw(c - kind.sign() * 2.0 * h, k, vol, t, df, kind).value)
                / h;
            assert!((slope - 1.0).abs() < 1e-3, "{kind:?}: slope {slope}");
        }
    }

    /// First- and second-order derivatives through the mode agree with
    /// central differences, the critical price entering the mode with its
    /// implicit slope.
    #[test]
    fn baw_derivatives_agree_with_bumps() {
        let (k, t) = (112.0, 0.6);
        let base = (110.0, 0.07, (-0.045_f64 * 0.6).exp());
        let value = |f: f64, v: f64, d: f64, kind| baw(f, k, v, t, d, kind).value;
        for kind in [OptionKind::Call, OptionKind::Put] {
            let (f, v, d) = base;
            let forward_value = |df_dir: [f64; 3]| {
                barone_adesi_whaley_on_future(
                    FirstOrderForward::with_derivative(f, df_dir[0]),
                    k,
                    FirstOrderForward::with_derivative(v, df_dir[1]),
                    t,
                    FirstOrderForward::with_derivative(d, df_dir[2]),
                    kind,
                )
                .expect("lognormal")
                .value
                .first_derivative()
            };
            let h = 1e-5;
            let fd = [
                (value(f + h, v, d, kind) - value(f - h, v, d, kind)) / (2.0 * h),
                (value(f, v + h * 1e-2, d, kind) - value(f, v - h * 1e-2, d, kind))
                    / (2.0 * h * 1e-2),
                (value(f, v, d + h * 1e-2, kind) - value(f, v, d - h * 1e-2, kind))
                    / (2.0 * h * 1e-2),
            ];
            for (i, dir) in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
                .iter()
                .enumerate()
            {
                let ad = forward_value(*dir);
                assert!(
                    (ad - fd[i]).abs() <= 1e-6 * fd[i].abs().max(1.0),
                    "{kind:?} input {i}: AD {ad} vs FD {}",
                    fd[i]
                );
            }
            let gamma = barone_adesi_whaley_on_future(
                crate::qad::SecondOrderForward::variable(f),
                k,
                crate::qad::SecondOrderForward::constant(v),
                t,
                crate::qad::SecondOrderForward::constant(d),
                kind,
            )
            .expect("lognormal")
            .value
            .second_derivative();
            let hg = 1e-3;
            let fd_gamma = (value(f + hg, v, d, kind) - 2.0 * value(f, v, d, kind)
                + value(f - hg, v, d, kind))
                / (hg * hg);
            assert!(
                (gamma - fd_gamma).abs() <= 1e-6 * fd_gamma.abs().max(1.0),
                "{kind:?} gamma: AD {gamma} vs FD {fd_gamma}"
            );
            // The critical price moves with the vol and the discount, and
            // the second order sees it move: volga and the discount's
            // convexity, each against a central second difference.
            let second = |vol_seeded: bool| {
                let seeded = |x: f64, on: bool| {
                    if on {
                        crate::qad::SecondOrderForward::variable(x)
                    } else {
                        crate::qad::SecondOrderForward::constant(x)
                    }
                };
                barone_adesi_whaley_on_future(
                    crate::qad::SecondOrderForward::constant(f),
                    k,
                    seeded(v, vol_seeded),
                    t,
                    seeded(d, !vol_seeded),
                    kind,
                )
                .expect("lognormal")
                .value
                .second_derivative()
            };
            let hv = 1e-4;
            let fd_volga = (value(f, v + hv, d, kind) - 2.0 * value(f, v, d, kind)
                + value(f, v - hv, d, kind))
                / (hv * hv);
            let volga = second(true);
            assert!(
                (volga - fd_volga).abs() <= 1e-4 * fd_volga.abs().max(1.0),
                "{kind:?} volga: AD {volga} vs FD {fd_volga}"
            );
            let fd_dd = (value(f, v, d + hv, kind) - 2.0 * value(f, v, d, kind)
                + value(f, v, d - hv, kind))
                / (hv * hv);
            let dd = second(false);
            assert!(
                (dd - fd_dd).abs() <= 1e-4 * fd_dd.abs().max(1.0),
                "{kind:?} discount convexity: AD {dd} vs FD {fd_dd}"
            );
        }
    }
}
