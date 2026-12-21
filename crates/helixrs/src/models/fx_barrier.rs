//! Continuous zero-rebate barriers and three-quote vanna-volga replication.
//! Prices are undiscounted in quote units per unit of base. The caller
//! discounts once to delivery. Carry and variance rates are constant to expiry.
use crate::core::scalar::Scalar;
use crate::{FxBarrier, OptionKind};

fn vanilla<R: Scalar>(f: R, k: R, sd: R, kind: OptionKind) -> R {
    let sign = kind.sign();
    if sd.value() <= 0. {
        let payoff = (f - k) * sign;
        return if payoff.value() > 0. {
            payoff
        } else {
            R::additive_identity()
        };
    }
    let d1 = (f / k).ln() / sd + sd * 0.5;
    (f * (d1 * sign).normal_cdf() - k * ((d1 - sd) * sign).normal_cdf()) * sign
}

fn bounded<R: Scalar>(x: R, cap: R) -> R {
    if x.value() <= 0. {
        R::additive_identity()
    } else if x.value() >= cap.value() {
        cap
    } else {
        x
    }
}

// Integrate the killed log-spot density over the profitable part of the
// corridor. The image at s has drift weight exp(s*m/variance). Truncating
// the integration domain also bounds cancellation in remote normal tails.
fn out<R: Scalar>(
    spot: R,
    expiry_forward: R,
    f: R,
    k: R,
    sd: R,
    kind: OptionKind,
    b: FxBarrier,
) -> Result<R, &'static str> {
    if b.touched(spot.value()) {
        return Ok(R::additive_identity());
    }
    let plain = vanilla(f, k, sd, kind);
    if sd.value() == 0. {
        return Ok(if b.touched(expiry_forward.value()) {
            R::additive_identity()
        } else {
            plain
        });
    }
    let var = sd * sd;
    let m = (expiry_forward / spot).ln() - var * 0.5;
    let lower = b.lower.map(|x| (R::from(x) / spot).ln());
    let upper = b.upper.map(|x| (R::from(x) / spot).ln());
    let cutoff = (k / f).ln() + m + var * 0.5;
    let mut lo = lower.unwrap_or(m - sd * 12.);
    let mut hi = upper.unwrap_or(m + var + sd * 12.);
    match kind {
        OptionKind::Call if cutoff.value() > lo.value() => lo = cutoff,
        OptionKind::Put if cutoff.value() < hi.value() => hi = cutoff,
        _ => (),
    }
    if lo.value() >= hi.value() {
        return Ok(R::additive_identity());
    }
    let image = |s: R| {
        let mass = |shift: R| {
            let a = (lo - m - s - shift) / sd;
            let z = (hi - m - s - shift) / sd;
            let prob = if a.value() > 0. {
                (-a).normal_cdf() - (-z).normal_cdf()
            } else {
                z.normal_cdf() - a.normal_cdf()
            };
            if prob.value() <= 0. {
                R::additive_identity()
            } else {
                (prob.ln() + s * ((m + shift) / var)).exponential()
            }
        };
        (f * mass(var) - k * mass(R::additive_identity())) * kind.sign()
    };
    let value = match (lower, upper) {
        (Some(l), Some(u)) => {
            let period = (u - l) * 2.;
            let mut sum = image(R::additive_identity()) - image(l * 2.);
            let mut converged = false;
            for i in 1..=512 {
                let s = period * f64::from(i);
                sum = sum + image(s) - image(s + l * 2.) + image(-s) - image(l * 2. - s);
                if s.value()
                    > 2. * period.value() + 12. * sd.value() + m.value().abs() + var.value()
                {
                    converged = true;
                    break;
                }
            }
            if !converged {
                return Err("double barrier image series did not converge");
            }
            sum
        }
        (Some(h), None) | (None, Some(h)) => image(R::additive_identity()) - image(h * 2.),
        _ => return Err("missing FX barrier level"),
    };
    if !value.value().is_finite() {
        return Err("nonfinite barrier image series");
    }
    Ok(bounded(value, plain))
}

// Three vanilla hedges span vega, vanna and volga. In d2 coordinates the
// hedge equations are the zeroth, first and second vega-weighted moments.
fn correction<R: Scalar>(
    f: R,
    sd: R,
    nodes: [(R, R); 3],
    moments: [R; 3],
) -> Result<R, &'static str> {
    let d = nodes.map(|(strike, _)| (f / strike).ln() / sd - sd * 0.5);
    if !(d[0].value() > d[1].value() && d[1].value() > d[2].value()) {
        return Err("unordered FX smile anchors");
    }
    let [m0, m1, m2] = moments;
    let mut value = R::additive_identity();
    for (i, (strike, market_sd)) in nodes.into_iter().enumerate() {
        let a = d[(i + 1) % 3];
        let b = d[(i + 2) % 3];
        let vega = f * (d[i] + sd).normal_density();
        if vega.value() <= 1e-15 {
            return Err("singular FX vanna-volga hedge");
        }
        let weight = (m2 - (a + b) * m1 + a * b * m0) / ((d[i] - a) * (d[i] - b) * vega);
        let kind = if strike.value() < f.value() {
            OptionKind::Put
        } else {
            OptionKind::Call
        };
        value =
            value + weight * (vanilla(f, strike, market_sd, kind) - vanilla(f, strike, sd, kind));
    }
    if !value.value().is_finite() {
        return Err("nonfinite vanna-volga correction");
    }
    Ok(value)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn price<R: Scalar>(
    spot: R,
    expiry_forward: R,
    f: R,
    strike: f64,
    vol: R,
    t: f64,
    kind: OptionKind,
    barrier: Option<FxBarrier>,
    anchors: Option<[(R, R); 3]>,
) -> Result<R, &'static str> {
    if !(strike > 0. && strike.is_finite() && f.value() > 0. && vol.value() >= 0.) {
        return Err("invalid FX option inputs");
    }
    let k = R::from(strike);
    let root = t.max(0.).sqrt();
    let sd = vol * root;
    let mut plain = vanilla(f, k, sd, kind);
    let nodes = anchors.map(|ns| ns.map(|(x, v)| (x, v * root)));
    if let Some(ns) = nodes {
        if sd.value() <= 0. {
            return Err("vanna-volga requires positive ATM volatility");
        }
        let d2 = (f / k).ln() / sd - sd * 0.5;
        let vega = f * (d2 + sd).normal_density();
        plain = plain + correction(f, sd, ns, [vega, vega * d2, vega * d2 * d2])?;
        let intrinsic = vanilla(f, k, R::additive_identity(), kind);
        let cap = if kind == OptionKind::Call { f } else { k };
        if plain.value() < intrinsic.value() {
            plain = intrinsic;
        }
        if plain.value() > cap.value() {
            plain = cap;
        }
    }
    let Some(b) = barrier else { return Ok(plain) };
    let mut ko = out(spot, expiry_forward, f, k, sd, kind, b)?;
    if let Some(ns) = nodes
        && !b.touched(spot.value())
    {
        // Differentiate the barrier with respect to total standard deviation
        // and a proportional spot move, keeping carry and levels fixed.
        let h = sd * 0.001;
        let step = 1e-4_f64.min(
            b.lower
                .into_iter()
                .chain(b.upper)
                .map(|x| 0.25 * (x / spot.value() - 1.).abs())
                .fold(1., f64::min),
        );
        if step < 1e-10 {
            return Ok(if b.action == crate::core::sides::BarrierAction::KnockIn {
                plain
            } else {
                R::additive_identity()
            });
        }
        let bumped = |x: f64, s: R| out(spot * x, expiry_forward * x, f * x, k, s, kind, b);
        let up = bumped(1., sd + h)?;
        let down = bumped(1., sd - h)?;
        let vega = (up - down) / (h * 2.);
        let volga = (up - ko * 2. + down) / (h * h);
        let mixed =
            (bumped(1. + step, sd + h)? - bumped(1. + step, sd - h)? - bumped(1. - step, sd + h)?
                + bumped(1. - step, sd - h)?)
                / (h * (4. * step));
        let m1 = -mixed * sd;
        ko = bounded(
            ko + correction(f, sd, ns, [vega, m1, volga * sd - m1 * sd])?,
            plain,
        );
    }
    Ok(if b.action == crate::core::sides::BarrierAction::KnockIn {
        plain - ko
    } else {
        ko
    })
}
