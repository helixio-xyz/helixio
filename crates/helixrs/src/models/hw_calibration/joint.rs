//! Price-space calibration under the expiry forward measure.
use super::{
    CalibratedSigma, CalibrationError, CollateralSpec, Currency, InstrumentFit, MarketContext,
    PHI_0, RiskFactors, SigmaShape, SigmaTerm, StripPoint, YieldCurve, market_legs, yf,
};
use crate::models::short_rate::phi1;
use crate::qad::{
    SecondOrderForward,
    special::{normal_cdf, normal_density},
};

type Pair = [f64; 2]; // sigma, mean reversion

struct Point {
    expiry: f64,
    discount: f64,
    // Time from expiry and present value of each coupon plus principal.
    flows: Vec<Pair>,
    target: f64,
    vega: f64,
}

#[derive(Default, Clone, Copy)]
struct Symmetric {
    ss: f64,
    sa: f64,
    aa: f64,
}

impl Symmetric {
    fn solve(self, [x, y]: Pair) -> Option<Pair> {
        let det = self.ss * self.aa - self.sa * self.sa;
        if self.ss <= 0. || self.aa <= 0. || det <= 1e-12 * self.ss * self.aa {
            return None;
        }
        let result = [
            (self.aa * x - self.sa * y) / det,
            (self.ss * y - self.sa * x) / det,
        ];
        result.iter().all(|x| x.is_finite()).then_some(result)
    }
}

struct Price {
    value: f64,
    gradient: Pair,
    curvature: Symmetric,
}

impl Point {
    fn price(
        &self,
        [sigma, a]: Pair,
        buffer: &mut Vec<(f64, SecondOrderForward<f64>)>,
    ) -> Option<Price> {
        let speed = SecondOrderForward::with_derivatives(a, 1., 0.);
        let scale = phi1(speed * 2., self.expiry).sqrt();
        buffer.clear();
        let mut largest = 0.0_f64;
        for &[dt, pv] in &self.flows {
            let b = scale * phi1(speed, dt);
            largest = largest.max(sigma * b.value());
            buffer.push((pv, b));
        }
        // At the money the cash flows sum to the expiry discount. The
        // boundary lies between -max(b_i sigma)/2 and zero for positive flows.
        let mut z = 0.;
        let mut lo = -0.5 * largest;
        let mut hi = 0.;
        for _ in 0..60 {
            let mut gap = -self.discount;
            let mut slope = 0.;
            for &(pv, b) in buffer.iter() {
                let vol = sigma * b.value();
                let w = pv * (-vol * (z + 0.5 * vol)).exp();
                gap += w;
                slope += w * vol;
            }
            if gap.abs() <= 2e-15 * self.discount {
                return self.derivatives(sigma, z, buffer);
            }
            if gap > 0. {
                lo = z;
            } else {
                hi = z;
            }
            let next = z + gap / slope;
            z = if next > lo && next < hi {
                next
            } else {
                f64::midpoint(lo, hi)
            };
        }
        None
    }

    fn derivatives(
        &self,
        sigma: f64,
        z: f64,
        flows: &[(f64, SecondOrderForward<f64>)],
    ) -> Option<Price> {
        let mut value = self.discount * normal_cdf(-z);
        let [mut gs, mut ga] = [0.; 2];
        let [mut ds, mut da] = [0.; 2];
        let mut denom = 0.;
        let mut h = Symmetric::default();
        for &(pv, b) in flows {
            let vol = sigma * b.value();
            let x = z + vol;
            let w = pv * normal_density(x);
            let s = b.value();
            let a = sigma * b.first_derivative();
            value -= pv * normal_cdf(-x);
            gs += w * s;
            ga += w * a;
            ds += w * x * s;
            da += w * x * a;
            denom += w * vol;
            h.ss -= w * x * s * s;
            h.sa += w * (b.first_derivative() - x * s * a);
            h.aa += w * (sigma * b.second_derivative() - x * a * a);
        }
        // The boundary cancels from the first derivative. Differentiating
        // the exercise equation gives dz/d(sigma,a) = -(ds,da)/denom.
        if denom <= 0. {
            return None;
        }
        h.ss += ds * ds / denom;
        h.sa += ds * da / denom;
        h.aa += da * da / denom;
        Some(Price {
            value,
            gradient: [gs, ga],
            curvature: h,
        })
    }
}

#[derive(Default)]
struct System {
    norm2: f64,
    gradient: Pair,
    normal: Symmetric,
    hessian: Symmetric,
    prices: Vec<Price>,
}

fn evaluate(points: &[Point], params: Pair) -> Option<System> {
    let mut buffer = Vec::new();
    let mut system = System {
        prices: Vec::with_capacity(points.len()),
        ..System::default()
    };
    for point in points {
        let p = point.price(params, &mut buffer)?;
        let [s, a] = p.gradient;
        let r = p.value - point.target;
        system.norm2 += r * r;
        system.gradient[0] += r * s;
        system.gradient[1] += r * a;
        system.normal.ss += s * s;
        system.normal.sa += s * a;
        system.normal.aa += a * a;
        system.hessian.ss += s * s + r * p.curvature.ss;
        system.hessian.sa += s * a + r * p.curvature.sa;
        system.hessian.aa += a * a + r * p.curvature.aa;
        system.prices.push(p);
    }
    system.norm2.is_finite().then_some(system)
}

fn solve(points: &[Point]) -> Result<(Pair, System, usize), CalibrationError> {
    let mut x = [0.01, 0.03];
    let mut current = evaluate(points, x).ok_or(CalibrationError::SingularJacobian)?;
    let mut count = 1;
    for _ in 0..80 {
        let gn = current
            .normal
            .solve(current.gradient)
            .ok_or(CalibrationError::SingularJacobian)?;
        let small = |[ds, da]: Pair| ds.abs() < 1e-13 && da.abs() < 1e-11;
        let newton = current.hessian.solve(current.gradient);
        if small(gn) && newton.is_some_and(small) {
            return Ok((x, current, count));
        }
        // Use the exact Hessian near a noisy minimum. Away from it the
        // positive normal matrix gives a descent direction even at a saddle.
        let [ds, da] = if gn[0].abs() < 0.001 && gn[1].abs() < 0.01 {
            newton.unwrap_or(gn)
        } else {
            gn
        };
        let mut scale = 1.;
        let mut accepted = false;
        for _ in 0..32 {
            let candidate = [x[0] - scale * ds, x[1] - scale * da];
            if candidate.iter().all(|v| v.is_finite() && *v > 0.) {
                count += 1;
                if let Some(next) = evaluate(points, candidate)
                    && next.norm2 <= current.norm2 + 1e-15 * current.norm2.sqrt()
                {
                    current = next;
                    x = candidate;
                    accepted = true;
                    break;
                }
            }
            scale *= 0.5;
        }
        if !accepted {
            break;
        }
    }
    Err(CalibrationError::StripNoConvergence {
        residual: current.norm2.sqrt(),
    })
}

/// Fit positive flat volatility and mean reversion simultaneously to ATM
/// normal swaption quotes. The objective is the unweighted sum of squared
/// price errors per unit notional. Rows and quote derivatives retain input
/// order. Supply at least two distinct, independently informative points.
///
/// # Errors
/// Invalid dates, repeated points, nonpositive quotes, negative forwards,
/// missing market data, rank deficiency and failure to find an interior
/// minimum are reported as calibration errors.
pub fn calibrate_hull_white_joint(
    market: &MarketContext,
    currency: Currency,
    collateral: impl Into<CollateralSpec>,
    strip: &[StripPoint],
) -> Result<CalibratedSigma, CalibrationError> {
    let collateral = &collateral.into();
    if strip.is_empty() {
        return Err(CalibrationError::EmptyStrip);
    }
    if strip.len() < 2 {
        return Err(CalibrationError::SingularJacobian);
    }
    let lift = market.lift::<f64>();
    let view = market.view(&lift)?;
    let factors = RiskFactors::discounted_by(collateral);
    let disc = view.resolve(&factors)?.disc;
    let valuation = disc.reference_date();
    for (i, p) in strip.iter().enumerate() {
        if p.expiry <= valuation || p.end <= p.expiry || strip[..i].contains(p) {
            return Err(CalibrationError::Malformed(
                "joint Hull-White needs distinct future swaption points with expiry before end",
            ));
        }
    }
    let legs = market_legs(&view, &disc, currency, valuation, strip)?;
    let mut points = Vec::with_capacity(strip.len());
    for (i, u) in legs.underlyings.iter().enumerate() {
        if !(legs.quotes[i].is_finite() && legs.quotes[i] > 0. && legs.forwards[i] >= 0.) {
            return Err(CalibrationError::Malformed(
                "joint Hull-White needs positive normal vols and nonnegative swap forwards",
            ));
        }
        let expiry = strip[i].expiry;
        let mut flows = Vec::with_capacity(u.pay_dates.len());
        for (&date, &tau) in u.pay_dates.iter().zip(&u.accruals) {
            let coupon = legs.forwards[i] * tau + f64::from(u8::from(date == strip[i].end));
            flows.push([yf(expiry, date), disc.discount(date)? * coupon]);
        }
        points.push(Point {
            expiry: u.life,
            discount: disc.discount(expiry)?,
            flows,
            target: legs.markets[i],
            vega: legs.annuities[i] * u.life.sqrt() * PHI_0,
        });
    }
    let ([sigma, mean_reversion], system, evaluations) = solve(&points)?;
    let mut fits = Vec::with_capacity(strip.len());
    let mut ds = Vec::with_capacity(strip.len());
    let mut da = Vec::with_capacity(strip.len());
    for (i, (p, q)) in system.prices.iter().zip(points).enumerate() {
        // Differentiate J^T r = 0, retaining sum(r_i Hessian(P_i)).
        let [s, a] = system
            .hessian
            .solve(p.gradient.map(|v| v * q.vega))
            .ok_or(CalibrationError::SingularJacobian)?;
        ds.push(s);
        da.push(a);
        fits.push(InstrumentFit {
            point: strip[i],
            market: q.target,
            model: p.value,
            vol_misfit: (p.value - q.target) / q.vega,
        });
    }
    Ok(CalibratedSigma {
        currency,
        mean_reversion,
        shape: SigmaShape::Flat,
        sigma: SigmaTerm::Flat(sigma),
        piece_ends: Vec::new(),
        d_sigma_d_vol: vec![ds],
        d_mean_reversion_d_vol: Some(da),
        fits,
        evaluations,
        surface_points: legs.surface_points,
    })
}
