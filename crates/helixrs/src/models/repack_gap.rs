//! The repack gap charge, in closed form.
//!
//! On the issuer's default the SPV holds the collateral's recovery `R·N` and
//! owes the bank its swap's close-out value. Default is placed at the end of
//! each floating period still to come, where the bank's remaining claim is an
//! exact **riskless coupon bond** in the Hull-White state: the collateral's
//! coupons and redemption, less the spread and the deterministic projection
//! basis on every later floating period — the swap's own projected coupon
//! over the discount curve's forward on its accrual. The bank pays the
//! floating leg, whose
//! index part with its final notional is worth exactly `N_f` at a reset, so
//! the swap is worth the claim bond less `N_f` to the bank, and the gap is
//! that bond over `N_f + R·N`, where positive — a call on the claim bond.
//!
//! - **Independent:** default timing does not depend on rates, so the charge is
//!   `Σ p_i · P(0,t_i)·E^{t_i}[g_i]`, a strip of Jamshidian bond calls weighted
//!   by the default probability over each period.
//! - **Correlated:** a Gaussian intensity `λ = y + ψ(t)`, `dy = −b·y dt + η dW`,
//!   correlated `ρ` with the Hull-White factor, `ψ` matching the market's
//!   risky discount factors. Default at `s` inside a period, with the gap read
//!   at its end `t`, is `E[D_t·λ_s·S_s·g(x_t)]`: under the measure that
//!   discounts to `t` and survives to `s` the factor's mean moves by
//!   `−Cov(x_t, ∫₀ˢy)`, and Stein's lemma turns `E[λ_s·g(x_t)]` into
//!   `λ̄_s·E[g] + Cov(x_t, y_s)·E[g′]` (see `DefaultTimeMoments`). The
//!   period's market default mass is charged at `s = t` exactly, and what the
//!   covariances add across the period by three-point Gauss–Legendre. At
//!   `ρ = 0` every cross term vanishes and the charge is the independent one
//!   exactly.
//!
//! The claim bond's state is the Hull-White factor `x_t` (zero mean under the
//! risk-neutral measure), in which `P(t,u|x) = P(0,u)/P(0,t) ·
//! exp(−B·C(t) − ½B²·V(0,t) − B·x)`.

use jiff::civil::Date;

use crate::cashflows::legs::OneCurve;
use crate::core::scalar::Scalar;
use crate::curves::discount::{YieldCurve, year_fraction};
use crate::curves::survival::SurvivalProbability;
use crate::instruments::repack::{RepackEngine, RepackNote};
use crate::market::context::{GaussianIntensity, HullWhiteParameters, PricingError, PricingView};
use crate::models::short_rate::phi1;

/// One default date's share of the gap charge.
#[derive(Clone, Debug)]
pub struct GapRow<R: Scalar> {
    /// The floating period end default is valued at.
    pub date: Date,
    /// The issuer's default probability over the period ending here.
    pub default_probability: R,
    /// The expected gap given default in the period, undiscounted, at the
    /// date — under the survival-forward measure for the correlated engine.
    pub expected_gap: R,
    /// This date's contribution to the charge, discounted to today.
    pub contribution: R,
}

/// The repack gap charge and its rows, in the pricing mode.
#[derive(Clone, Debug)]
pub struct GapCharge<R: Scalar> {
    /// The charge: the sum of the rows' contributions.
    pub charge: R,
    /// One row per default date, in date order.
    pub rows: Vec<GapRow<R>>,
}

impl GapCharge<f64> {
    /// The rows as a table, one per default date: `date`,
    /// `default_probability`, `expected_gap` and `contribution`.
    #[must_use]
    pub fn records(&self) -> crate::market::frame::Records {
        use crate::market::frame::{Column, Records};
        let number =
            |read: fn(&GapRow<f64>) -> f64| Column::Number(self.rows.iter().map(read).collect());
        Records::new(vec![
            (
                "date",
                Column::Date(self.rows.iter().map(|r| Some(r.date)).collect()),
            ),
            ("default_probability", number(|r| r.default_probability)),
            ("expected_gap", number(|r| r.expected_gap)),
            ("contribution", number(|r| r.contribution)),
        ])
    }
}

/// `∫_{v1}^{v2} e^{−k·v} dv = e^{−k·v1}·φ(k, v2 − v1)`.
pub(crate) fn exp_integral<R: Scalar>(k: R, v1: f64, v2: f64) -> R {
    (-(k * v1)).exponential() * phi1(k, v2 - v1)
}

/// The two rate–credit cross moments at `t`, per volatility piece:
/// `Cov(x_t, ∫₀ᵗy) = ρη ∫σ(u)e^{−a(t−u)}B_b(u,t)du` and
/// `Cov(x_t, y_t) = ρη ∫σ(u)e^{−(a+b)(t−u)}du`. Linear in σ: these are
/// covariances between two factors, not a variance.
pub(crate) fn cross_moments<R: Scalar>(
    params: &HullWhiteParameters<R>,
    intensity: &GaussianIntensity<R>,
    t: f64,
) -> (R, R) {
    let (a, b) = (params.mean_reversion, intensity.mean_reversion);
    let scale = intensity.correlation * intensity.vol;
    let (mut x_int_y, mut x_y) = (R::additive_identity(), R::additive_identity());
    for (lo, hi, sigma) in params.sigma.overlapping(0.0, t) {
        let (v1, v2) = (t - hi, t - lo);
        let both = exp_integral(a + b, v1, v2);
        x_int_y = x_int_y + sigma * (exp_integral(a, v1, v2) - both) / b;
        x_y = x_y + sigma * both;
    }
    (x_int_y * scale, x_y * scale)
}

/// The rate–credit moments for default at `s` with the gap read at `t ≥ s`,
/// each `Cov(x_s, ·)` carried to `t` along the factor's mean reversion. With
/// `c₁ = Cov(x_s, ∫₀ˢy)`, `c₂ = Cov(x_s, y_s)` and `B = B_a(s, t)`:
///
/// `E[D_t·λ_s·S_s·g(x_t)] = P(0,t)·S(s)·lift·((h(s) + intensity_mean)·E[g] +
/// stein·E[g′])`, the expectations with the factor's mean moved by `−shift`
/// from its forward-measure mean, where
///
/// - `shift = Cov(x_t, ∫₀ˢy) = e^{−a(t−s)}·c₁`;
/// - `lift = exp(Cov(∫ₛᵗx, ∫₀ˢy)) = exp(B·c₁)`, the discount past `s`
///   against the survival to it;
/// - `intensity_mean = Cov(x_s, ∫₀ˢy) − Cov(y_s, ∫ₛᵗx) = c₁ − B·c₂`, what the
///   measure adds to `λ_s` over the market hazard;
/// - `stein = Cov(x_t, y_s) = e^{−a(t−s)}·c₂`.
///
/// At `s = t` it is the survival-forward measure at `t` and Stein's lemma.
struct DefaultTimeMoments<R: Scalar> {
    shift: R,
    lift: R,
    intensity_mean: R,
    stein: R,
}

impl<R: Scalar> DefaultTimeMoments<R> {
    fn at(
        params: &HullWhiteParameters<R>,
        intensity: &GaussianIntensity<R>,
        s: f64,
        t: f64,
    ) -> Self {
        let (c1, c2) = cross_moments(params, intensity, s);
        let decay = (-(params.mean_reversion * (t - s))).exponential();
        let duration = params.b(s, t);
        Self {
            shift: decay * c1,
            lift: (duration * c1).exponential(),
            intensity_mean: c1 - duration * c2,
            stein: decay * c2,
        }
    }
}

/// One flow of the claim bond: the date it pays and its amount, in the mode.
pub(crate) type Flow<R> = (Date, R);

/// Three-point Gauss–Legendre on `[−1, 1]`: `(node, weight)`.
const GAUSS_LEGENDRE_3: [(f64, f64); 3] = [
    (-0.774_596_669_241_483_4, 5.0 / 9.0),
    (0.0, 8.0 / 9.0),
    (0.774_596_669_241_483_4, 5.0 / 9.0),
];

/// `(E[g], E[g′])` for the call `g(x) = (Σ c_j·P(t,u_j|x) − K)⁺` on a Gaussian
/// factor `x ~ N(mean, var)`, undiscounted at `t`.
///
/// The critical state `x*` solving `Σ c_j P(t,u_j|x*) = K` is found passively
/// and reattached by one Newton step in the mode, so `E[g′]` — whose value
/// moves with `x*` — carries its derivative too. A claim bond not decreasing
/// in the factor over the distribution's support is refused: Jamshidian's
/// decomposition needs one exercise boundary.
#[allow(clippy::too_many_arguments)]
fn gaussian_bond_call<R: Scalar>(
    params: &HullWhiteParameters<R>,
    curve: &dyn YieldCurve<R>,
    t: f64,
    t_date: Date,
    flows: &[Flow<R>],
    strike: R,
    mean: R,
    var: R,
) -> Result<(R, R), PricingError> {
    if flows.is_empty() {
        return Ok((R::additive_identity(), R::additive_identity()));
    }
    let reference = curve.reference_date();
    let p_t = curve.discount(t_date)?;
    let conv = params.drift_convexity(t);
    let v = params.variance(0.0, t);
    // P(t,u|x) = a_j·e^{−b_j·x}.
    let mut terms: Vec<(R, R, R)> = Vec::with_capacity(flows.len());
    for (date, amount) in flows {
        let u = year_fraction(reference, *date)?;
        let b = params.b(t, u);
        let a = curve.discount(*date)? / p_t * (-(b * conv) - b * b * v * 0.5).exponential();
        terms.push((*amount, a, b));
    }
    let claim = |x: f64| -> (f64, f64) {
        let (mut value, mut slope) = (0.0, 0.0);
        for (c, a, b) in &terms {
            let p = a.value() * (-b.value() * x).exp();
            value += c.value() * p;
            slope -= c.value() * b.value() * p;
        }
        (value, slope)
    };
    let (mu, sd) = (mean.value(), var.value().max(0.0).sqrt());
    let k = strike.value();
    if sd == 0.0 {
        // No optionality: the factor sits at its mean.
        let payoff = |m: R| -> (R, R) {
            let (mut value, mut slope) = (R::additive_identity(), R::additive_identity());
            for (c, a, b) in &terms {
                let p = *a * (-(*b * m)).exponential();
                value = value + *c * p;
                slope = slope - *c * *b * p;
            }
            (value, slope)
        };
        let (value, slope) = payoff(mean);
        return Ok(if value.value() > k {
            (value - strike, slope)
        } else {
            (R::additive_identity(), R::additive_identity())
        });
    }
    // One exercise boundary over the support the expectations integrate.
    for i in -12..=12 {
        let x = mu + sd * f64::from(i);
        if claim(x).1 >= 0.0 {
            return Err(PricingError::UnsupportedForProduct {
                entry_point: "a gap on a claim bond that does not fall as rates rise",
                product: "RepackNote",
            });
        }
    }
    // Newton on the monotone claim from the mean; bisection if it strays.
    let (mut lo, mut hi) = (mu - 40.0 * sd, mu + 40.0 * sd);
    let mut x = mu;
    for _ in 0..200 {
        let (value, slope) = claim(x);
        let r = value - k;
        if r > 0.0 {
            lo = x;
        } else {
            hi = x;
        }
        let newton = x - r / slope;
        let next = if newton > lo && newton < hi {
            newton
        } else {
            f64::midpoint(lo, hi)
        };
        if (next - x).abs() <= 1e-15 * x.abs().max(1.0) {
            x = next;
            break;
        }
        x = next;
    }
    // Reattach x* in the mode: one Newton step from the passive root.
    let (mut f, mut df) = (R::additive_identity(), R::additive_identity());
    for (c, a, b) in &terms {
        let p = *a * (-(*b * x)).exponential();
        f = f + *c * p;
        df = df - *c * *b * p;
    }
    let x_star = -(f - strike) / df + x;
    let sd_m = var.sqrt();
    let mut expected = R::additive_identity();
    let mut derivative = R::additive_identity();
    for (c, a, b) in &terms {
        let grown = *a * (-(*b * mean) + *b * *b * var * 0.5).exponential();
        let cdf = ((x_star - mean + *b * var) / sd_m).normal_cdf();
        expected = expected + *c * grown * cdf;
        derivative = derivative - *c * *b * grown * cdf;
    }
    expected = expected - strike * ((x_star - mean) / sd_m).normal_cdf();
    Ok((expected, derivative))
}

/// The bank's claim on the SPV as a riskless coupon bond, per default date:
/// the collateral's flows after the date, less the spread and today's
/// projection basis on every floating coupon starting at or after it; struck
/// at `N_f + R·N`, the `N_f` being what the floating leg's index part with its
/// final notional is worth at a reset.
pub(crate) struct ClaimTerms<R: Scalar> {
    /// The collateral's flows after today, in currency.
    pub(crate) bond_flows: Vec<(Date, f64)>,
    /// Each floating coupon still to pay: accrual start, accrual end,
    /// payment date, and its spread plus basis amount on the floating
    /// notional.
    pub(crate) periods: Vec<(Date, Date, Date, R)>,
    /// The floating notional `N_f`.
    pub(crate) floating_notional: f64,
    /// `N_f + R·N`.
    pub(crate) strike: R,
}

impl<R: Scalar> ClaimTerms<R> {
    /// The claim terms of `note` on `view`, at the issuer's `recovery`.
    pub(crate) fn of(
        note: &RepackNote,
        view: &PricingView<'_, R>,
        recovery: R,
    ) -> Result<Self, PricingError> {
        let (as_of, disc, fwd, swap) = (view.as_of, &view.disc, view.projection(), &note.swap);
        let face = swap.bond.bond.face;
        // A cross-currency note's floating leg runs in the notes' currency.
        let floating_notional =
            swap.annuity_notional() * note.cross_currency.as_ref().map_or(1.0, |c| c.fx_rate);
        let bond_flows = swap
            .bond
            .bond
            .dated_flows_per_100(as_of)
            .into_iter()
            .map(|(date, amount)| (date, amount * face / 100.0))
            .collect();
        // Each floating coupon pays the spread plus the basis of the swap's
        // own projected coupon over the discount curve's forward on the same
        // accrual. The discount-curve part telescopes to `N_f` at a reset,
        // which the strike holds; what is left is the leg the swap values,
        // coupon by coupon.
        let projection = OneCurve(fwd);
        let mut periods = Vec::new();
        for coupon in swap.floating.coupons() {
            let (Some(start), Some(end)) = (coupon.accrual_start(), coupon.accrual_end()) else {
                continue;
            };
            let pay = coupon.payment_date();
            if pay <= as_of {
                continue;
            }
            let tau = coupon.year_fraction();
            let basis = if start >= as_of {
                let projected = coupon
                    .project_with::<R, _>(&projection, &view.fixings, as_of)?
                    .amount;
                projected - (disc.discount(start)? / disc.discount(end)? - 1.0)
            } else {
                R::additive_identity()
            };
            periods.push((
                start,
                end,
                pay,
                (basis + swap.spread * tau) * floating_notional,
            ));
        }
        Ok(Self {
            bond_flows,
            periods,
            floating_notional,
            strike: recovery * face + floating_notional,
        })
    }

    /// The default dates: each floating period end still to come.
    pub(crate) fn default_dates(&self) -> Vec<Date> {
        self.periods.iter().map(|(_, end, _, _)| *end).collect()
    }

    /// The claim bond's flows after `t_date`.
    pub(crate) fn flows_after(&self, t_date: Date) -> Vec<Flow<R>> {
        let mut flows: Vec<Flow<R>> = self
            .bond_flows
            .iter()
            .filter(|(date, _)| *date > t_date)
            .map(|(date, amount)| (*date, R::from(*amount)))
            .collect();
        for (start, _, pay, amount) in &self.periods {
            if *start >= t_date {
                flows.push((*pay, -*amount));
            }
        }
        flows
    }
}

/// The repack gap charge of `note` against `view`, under the note's engine.
///
/// # Errors
/// [`PricingError::UnsupportedForProduct`] for a note declaring a valuation
/// trigger (it needs the simulation), a view without the Hull-White
/// parameters, the issuer's credit or market recovery, or — under the
/// correlated engine — the issuer's credit-intensity parameters, and for a
/// claim bond with more than one exercise boundary; curve errors otherwise.
// One pass over the default dates, the claim bond assembled per date beside
// its charge: splitting it would pass a dozen locals between the halves.
pub fn repack_gap<R: Scalar>(
    note: &RepackNote,
    view: &PricingView<'_, R>,
) -> Result<GapCharge<R>, PricingError> {
    let missing = |entry_point: &'static str| PricingError::UnsupportedForProduct {
        entry_point,
        product: "RepackNote",
    };
    if note.cross_currency.is_some() {
        return Err(missing(
            "the closed forms on a cross-currency note: its gap is simulate_repack_gap's",
        ));
    }
    if note.trigger.is_some() {
        return Err(missing(
            "a gap charge with a valuation trigger, which needs the simulation: simulate_repack_gap",
        ));
    }
    let params = view
        .hull_white
        .as_ref()
        .ok_or_else(|| missing("a gap charge without resolved Hull-White parameters"))?;
    let credit = view
        .credit
        .as_ref()
        .ok_or_else(|| missing("a gap charge without the issuer's credit curve"))?;
    let recovery = credit
        .recovery()
        .ok_or_else(|| missing("a gap charge without the issuer's market recovery"))?;
    let intensity = match note.engine {
        RepackEngine::Independent => None,
        RepackEngine::Correlated => Some(view.credit_intensity.as_ref().ok_or_else(|| {
            missing("a correlated gap charge without the issuer's credit intensity")
        })?),
    };

    let as_of = view.as_of;
    let disc = &view.disc;
    let terms = ClaimTerms::of(note, view, recovery)?;
    let strike = terms.strike;

    let mut rows = Vec::with_capacity(terms.periods.len());
    let mut charge = R::additive_identity();
    let mut prev = (as_of, R::from(1.0));
    for t_date in terms.default_dates() {
        let t = year_fraction(as_of, t_date)?;
        let survival = credit.survival_probability(t_date)?;
        let p = prev.1 - survival;
        let dt = t - year_fraction(as_of, prev.0)?;
        let flows = terms.flows_after(t_date);
        let discount = disc.discount(t_date)?;
        let forward_mean = -params.drift_convexity(t);
        let var = params.variance(0.0, t);
        let (expected, contribution) = match intensity {
            None => {
                let (g, _) =
                    gaussian_bond_call(params, disc, t, t_date, &flows, strike, forward_mean, var)?;
                (g, discount * p * g)
            }
            Some(intensity) => {
                let (x_int_y, _) = cross_moments(params, intensity, t);
                let call = |mean: R| {
                    gaussian_bond_call(params, disc, t, t_date, &flows, strike, mean, var)
                };
                let (g, _) = call(forward_mean - x_int_y)?;
                // Default at `s` inside the period, the gap read at `t`: the
                // market's default mass at `G(μ_t)` exactly, plus what the
                // rate–credit covariances add across the period, by
                // Gauss–Legendre under the period's flat hazard.
                let t_prev = t - dt;
                let hazard = (prev.1 / survival).ln() / dt;
                let mut timing = R::additive_identity();
                for (node, weight) in GAUSS_LEGENDRE_3 {
                    let s = t_prev + 0.5 * dt * (1.0 + node);
                    let m = DefaultTimeMoments::at(params, intensity, s, t);
                    let (g_s, dg_s) = call(forward_mean - m.shift)?;
                    let survival_s = prev.1 * (-(hazard * (s - t_prev))).exponential();
                    let integrand = survival_s
                        * (hazard * (m.lift * g_s - g)
                            + m.lift * (m.intensity_mean * g_s + m.stein * dg_s));
                    timing = timing + integrand * (0.5 * dt * weight);
                }
                (g, discount * (p * g + timing))
            }
        };
        charge = charge + contribution;
        rows.push(GapRow {
            date: t_date,
            default_probability: p,
            expected_gap: expected,
            contribution,
        });
        prev = (t_date, survival);
    }
    Ok(GapCharge { charge, rows })
}

#[cfg(test)]
mod tests {
    use super::{DefaultTimeMoments, cross_moments, gaussian_bond_call};
    use crate::curves::discount::{PiecewiseDiscount, YieldCurve};
    use crate::curves::family::Curve;
    use crate::market::context::{GaussianIntensity, HullWhiteParameters, SigmaTerm};
    use jiff::civil::Date;

    const A: f64 = 0.03;
    const SIGMA: f64 = 0.010;
    const B: f64 = 0.20;
    const ETA: f64 = 0.010;
    const HAZARD: f64 = 0.03;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("valid date")
    }
    fn r() -> Date {
        d(2026, 1, 1)
    }
    fn curve() -> Curve {
        let pillars: Vec<(Date, f64)> = (1..=20)
            .map(|i| {
                let date = d(2026 + i, 1, 1);
                let t = crate::curves::discount::year_fraction(r(), date).expect("ordered");
                (date, (-0.03 * t).exp())
            })
            .collect();
        Curve::Piecewise(PiecewiseDiscount::from_discount_factors(r(), &pillars).expect("curve"))
    }

    /// `∫₀ᵗ f` by composite Gauss–Legendre, 4 points on 2000 panels per
    /// stretch, the stretches split at the volatility term's piece ends so no
    /// panel straddles a jump.
    fn integrate(f: impl Fn(f64) -> f64, t: f64) -> f64 {
        const X: [f64; 2] = [0.339_981_043_584_856, 0.861_136_311_594_053];
        const W: [f64; 2] = [0.652_145_154_862_546, 0.347_854_845_137_454];
        let mut cuts = vec![0.0];
        cuts.extend([1.0, 4.0].into_iter().filter(|c| *c < t));
        cuts.push(t);
        let mut total = 0.0;
        for w in cuts.windows(2) {
            let n = 2000;
            let h = (w[1] - w[0]) / f64::from(n);
            for k in 0..n {
                let mid = w[0] + h * (f64::from(k) + 0.5);
                for (x, wt) in X.iter().zip(&W) {
                    total += wt * h * 0.5 * (f(mid + x * h * 0.5) + f(mid - x * h * 0.5));
                }
            }
        }
        total
    }

    fn bb(k: f64, s: f64) -> f64 {
        (1.0 - (-k * s).exp()) / k
    }

    #[test]
    fn the_cross_moments_match_quadrature() {
        let params = HullWhiteParameters {
            mean_reversion: A,
            sigma: SigmaTerm::pieces(vec![1.0, 4.0], vec![0.008, 0.012]).expect("term"),
        };
        let sigma = |u: f64| if u <= 1.0 { 0.008 } else { 0.012 };
        for rho in [-0.6, 0.4] {
            let intensity = GaussianIntensity {
                mean_reversion: B,
                vol: ETA,
                correlation: rho,
            };
            for t in [0.5, 2.5, 7.0] {
                let (x_int_y, x_y) = cross_moments(&params, &intensity, t);
                let want_int =
                    rho * ETA * integrate(|u| sigma(u) * (-A * (t - u)).exp() * bb(B, t - u), t);
                let want_xy = rho * ETA * integrate(|u| sigma(u) * (-(A + B) * (t - u)).exp(), t);
                assert!(
                    (x_int_y - want_int).abs() <= 1e-10 * want_int.abs(),
                    "{t}: {x_int_y} {want_int}"
                );
                assert!(
                    (x_y - want_xy).abs() <= 1e-10 * want_xy.abs(),
                    "{t}: {x_y} {want_xy}"
                );
            }
        }
    }

    /// A small deterministic generator: SplitMix64 and Box–Muller.
    struct Normals(u64);
    impl Normals {
        fn uniform(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            #[allow(clippy::cast_precision_loss)]
            let u = (z >> 11) as f64 / (1_u64 << 53) as f64;
            u.max(f64::MIN_POSITIVE)
        }
        fn pair(&mut self) -> (f64, f64) {
            let (u, v) = (self.uniform(), self.uniform());
            let radius = (-2.0 * u.ln()).sqrt();
            let angle = 2.0 * std::f64::consts::PI * v;
            (radius * angle.cos(), radius * angle.sin())
        }
    }

    /// The closed form's integrand at `t` — `E[e^{−∫(r+λ)}·λ_t·g(x_t)]` by
    /// survival-forward measure and Stein's lemma — against an exact sampler of
    /// the joint Gaussian `(x_t, y_t, ∫x, ∫y)`, its covariances by quadrature.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn the_closed_form_matches_an_exact_sampler() {
        let c = curve();
        let view = c.view::<f64>();
        let params = HullWhiteParameters::flat(A, SIGMA);
        let t_date = d(2029, 1, 1);
        let t = crate::curves::discount::year_fraction(r(), t_date).expect("ordered");
        // A claim bond: five annual 5% coupons and the redemption, struck at
        // par plus a 20% recovery — a call near the money.
        let flows: Vec<(Date, f64)> = (1..=5)
            .map(|i| (d(2029 + i, 1, 1), if i == 5 { 1.05 } else { 0.05 }))
            .collect();
        let strike = 1.12;
        let (p_t, p_s) = (view.discount(t_date).expect("df"), (-HAZARD * t).exp());

        for (rho, seed) in [(-0.6, 7_u64), (0.3, 11)] {
            let intensity = GaussianIntensity {
                mean_reversion: B,
                vol: ETA,
                correlation: rho,
            };
            // The closed form.
            let (x_int_y, x_y) = cross_moments(&params, &intensity, t);
            let mean = -params.drift_convexity(t) - x_int_y;
            let var = params.variance(0.0, t);
            let (g, dg) = gaussian_bond_call(&params, &view, t, t_date, &flows, strike, mean, var)
                .expect("prices");
            let analytic = p_t * p_s * ((HAZARD + x_int_y) * g + x_y * dg);

            // The joint covariance of (x_t, y_t, ∫x, ∫y), by quadrature.
            let (s, e) = (SIGMA, ETA);
            let q = |f: &dyn Fn(f64) -> f64| integrate(f, t);
            let ea = |u: f64| (-A * (t - u)).exp();
            let eb = |u: f64| (-B * (t - u)).exp();
            let ba = |u: f64| bb(A, t - u);
            let b_b = |u: f64| bb(B, t - u);
            let cov = [
                [
                    q(&|u| s * s * ea(u) * ea(u)),
                    q(&|u| rho * s * e * ea(u) * eb(u)),
                    q(&|u| s * s * ea(u) * ba(u)),
                    q(&|u| rho * s * e * ea(u) * b_b(u)),
                ],
                [
                    0.0,
                    q(&|u| e * e * eb(u) * eb(u)),
                    q(&|u| rho * s * e * eb(u) * ba(u)),
                    q(&|u| e * e * eb(u) * b_b(u)),
                ],
                [
                    0.0,
                    0.0,
                    q(&|u| s * s * ba(u) * ba(u)),
                    q(&|u| rho * s * e * ba(u) * b_b(u)),
                ],
                [0.0, 0.0, 0.0, q(&|u| e * e * b_b(u) * b_b(u))],
            ];
            let full = |i: usize, j: usize| if i <= j { cov[i][j] } else { cov[j][i] };
            let mut l = [[0.0_f64; 4]; 4];
            for i in 0..4 {
                for j in 0..=i {
                    let sum: f64 = (0..j).map(|k| l[i][k] * l[j][k]).sum();
                    l[i][j] = if i == j {
                        (full(i, i) - sum).sqrt()
                    } else {
                        (full(i, j) - sum) / l[j][j]
                    };
                }
            }
            // Drifts: ∫φ = −ln P(0,t) + ½Var∫x; ψ matches the risky discount
            // factors, ∫ψ = −ln S + ½Var∫y + Cov(∫x,∫y), and its derivative.
            let int_phi = -p_t.ln() + 0.5 * full(2, 2);
            let int_psi = HAZARD * t + 0.5 * full(3, 3) + full(2, 3);
            let psi_t = HAZARD + full(1, 3) + full(0, 3) + full(1, 2);
            let conv = full(0, 2);
            let terms: Vec<(f64, f64, f64)> = flows
                .iter()
                .map(|(date, c)| {
                    let u = crate::curves::discount::year_fraction(r(), *date).expect("ordered");
                    let b = bb(A, u - t);
                    (
                        *c,
                        view.discount(*date).expect("df") / p_t
                            * (-b * conv - 0.5 * b * b * full(0, 0)).exp(),
                        b,
                    )
                })
                .collect();
            let mut rng = Normals(seed);
            let n = 400_000;
            let (mut sum, mut sum_sq) = (0.0, 0.0);
            for _ in 0..n / 2 {
                let (z0, z1) = rng.pair();
                let (z2, z3) = rng.pair();
                let z = [z0, z1, z2, z3];
                let mut v = [0.0; 4];
                for i in 0..4 {
                    v[i] = (0..=i).map(|k| l[i][k] * z[k]).sum();
                }
                let claim: f64 = terms
                    .iter()
                    .map(|(c, a, b)| c * a * (-b * v[0]).exp())
                    .sum();
                let sample = (-int_phi - v[2] - int_psi - v[3]).exp()
                    * (v[1] + psi_t)
                    * (claim - strike).max(0.0);
                sum += sample;
                sum_sq += sample * sample;
                // The antithetic draw shares no randomness with the next pair.
                let claim: f64 = terms.iter().map(|(c, a, b)| c * a * (b * v[0]).exp()).sum();
                let sample = (-int_phi + v[2] - int_psi + v[3]).exp()
                    * (-v[1] + psi_t)
                    * (claim - strike).max(0.0);
                sum += sample;
                sum_sq += sample * sample;
            }
            let count = f64::from(n);
            let estimate = sum / count;
            let error = ((sum_sq / count - estimate * estimate) / count).sqrt();
            assert!(
                (estimate - analytic).abs() <= 3.0 * error,
                "rho {rho}: sampler {estimate:e} ± {error:e} vs closed form {analytic:e}"
            );
        }
    }

    /// Default at `s` a year before the gap is read at `t`: the moments of
    /// [`DefaultTimeMoments`] against an exact sampler of `(x_t, y_s, ∫₀ᵗx,
    /// ∫₀ˢy)`, `E[e^{−∫₀ᵗr − ∫₀ˢλ}·λ_s·g(x_t)]`. A volatile intensity and a
    /// strong correlation make the in-period terms large enough that the
    /// moments at `t` — what a default placed at the period's end reads —
    /// are refused by the same sampler.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn the_default_time_moments_match_an_exact_sampler() {
        let c = curve();
        let view = c.view::<f64>();
        let params = HullWhiteParameters::flat(A, SIGMA);
        let t_date = d(2029, 1, 1);
        let t = crate::curves::discount::year_fraction(r(), t_date).expect("ordered");
        let s = t - 1.0;
        let eta = 0.05;
        let flows: Vec<(Date, f64)> = (1..=5)
            .map(|i| (d(2029 + i, 1, 1), if i == 5 { 1.05 } else { 0.05 }))
            .collect();
        let strike = 1.12;
        let (p_t, s_s) = (view.discount(t_date).expect("df"), (-HAZARD * s).exp());

        for (rho, seed) in [(-0.8, 13_u64), (0.8, 17)] {
            let intensity = GaussianIntensity {
                mean_reversion: B,
                vol: eta,
                correlation: rho,
            };
            let mean = -params.drift_convexity(t);
            let var = params.variance(0.0, t);
            let density = |m: &DefaultTimeMoments<f64>| {
                let (g, dg) = gaussian_bond_call(
                    &params,
                    &view,
                    t,
                    t_date,
                    &flows,
                    strike,
                    mean - m.shift,
                    var,
                )
                .expect("prices");
                p_t * s_s * m.lift * ((HAZARD + m.intensity_mean) * g + m.stein * dg)
            };
            let analytic = density(&DefaultTimeMoments::at(&params, &intensity, s, t));
            // What the period's end reads: every moment at `t`.
            let (c1, c2) = cross_moments(&params, &intensity, t);
            let at_end = density(&DefaultTimeMoments {
                shift: c1,
                lift: 1.0,
                intensity_mean: c1,
                stein: c2,
            });

            // (x_t, y_s, ∫₀ᵗx, ∫₀ˢy): the rate terms over [0, t], the credit
            // terms and every cross term over [0, s].
            let (sg, rse) = (SIGMA, rho * SIGMA * eta);
            let qt = |f: &dyn Fn(f64) -> f64| integrate(f, t);
            let qs = |f: &dyn Fn(f64) -> f64| integrate(f, s);
            let ea = |u: f64| (-A * (t - u)).exp();
            let ba = |u: f64| bb(A, t - u);
            let eb = |u: f64| (-B * (s - u)).exp();
            let b_b = |u: f64| bb(B, s - u);
            let cov = [
                [
                    qt(&|u| sg * sg * ea(u) * ea(u)),
                    qs(&|u| rse * ea(u) * eb(u)),
                    qt(&|u| sg * sg * ea(u) * ba(u)),
                    qs(&|u| rse * ea(u) * b_b(u)),
                ],
                [
                    0.0,
                    qs(&|u| eta * eta * eb(u) * eb(u)),
                    qs(&|u| rse * eb(u) * ba(u)),
                    qs(&|u| eta * eta * eb(u) * b_b(u)),
                ],
                [
                    0.0,
                    0.0,
                    qt(&|u| sg * sg * ba(u) * ba(u)),
                    qs(&|u| rse * ba(u) * b_b(u)),
                ],
                [0.0, 0.0, 0.0, qs(&|u| eta * eta * b_b(u) * b_b(u))],
            ];
            let full = |i: usize, j: usize| if i <= j { cov[i][j] } else { cov[j][i] };
            let mut l = [[0.0_f64; 4]; 4];
            for i in 0..4 {
                for j in 0..=i {
                    let sum: f64 = (0..j).map(|k| l[i][k] * l[j][k]).sum();
                    l[i][j] = if i == j {
                        (full(i, i) - sum).sqrt()
                    } else {
                        (full(i, j) - sum) / l[j][j]
                    };
                }
            }
            // ∫₀ᵗφ as before; ψ matches the risky discount factors to `s`, so
            // ∫₀ˢψ = −ln S(s) + ½Var∫₀ˢy + Cov(∫₀ˢx, ∫₀ˢy), and ψ(s) is its
            // derivative.
            let es = |u: f64| (-A * (s - u)).exp();
            let bs = |u: f64| bb(A, s - u);
            let int_phi = -p_t.ln() + 0.5 * full(2, 2);
            let int_psi = HAZARD * s + 0.5 * full(3, 3) + qs(&|u| rse * bs(u) * b_b(u));
            let psi_s =
                HAZARD + full(1, 3) + qs(&|u| rse * es(u) * b_b(u)) + qs(&|u| rse * bs(u) * eb(u));
            let conv = full(0, 2);
            let terms: Vec<(f64, f64, f64)> = flows
                .iter()
                .map(|(date, c)| {
                    let u = crate::curves::discount::year_fraction(r(), *date).expect("ordered");
                    let b = bb(A, u - t);
                    (
                        *c,
                        view.discount(*date).expect("df") / p_t
                            * (-b * conv - 0.5 * b * b * full(0, 0)).exp(),
                        b,
                    )
                })
                .collect();
            let mut rng = Normals(seed);
            let n = 400_000;
            let (mut sum, mut sum_sq) = (0.0, 0.0);
            for _ in 0..n / 2 {
                let (z0, z1) = rng.pair();
                let (z2, z3) = rng.pair();
                let z = [z0, z1, z2, z3];
                let mut v = [0.0; 4];
                for i in 0..4 {
                    v[i] = (0..=i).map(|k| l[i][k] * z[k]).sum();
                }
                for sign in [1.0, -1.0] {
                    let claim: f64 = terms
                        .iter()
                        .map(|(c, a, b)| c * a * (-b * sign * v[0]).exp())
                        .sum();
                    let sample = (-int_phi - sign * v[2] - int_psi - sign * v[3]).exp()
                        * (sign * v[1] + psi_s)
                        * (claim - strike).max(0.0);
                    sum += sample;
                    sum_sq += sample * sample;
                }
            }
            let count = f64::from(n);
            let estimate = sum / count;
            let error = ((sum_sq / count - estimate * estimate) / count).sqrt();
            assert!(
                (estimate - analytic).abs() <= 3.0 * error,
                "rho {rho}: sampler {estimate:e} ± {error:e} vs closed form {analytic:e}"
            );
            assert!(
                (estimate - at_end).abs() > 3.0 * error,
                "rho {rho}: the period-end moments {at_end:e} are not refused by {estimate:e} ± {error:e}"
            );
        }
    }
}
