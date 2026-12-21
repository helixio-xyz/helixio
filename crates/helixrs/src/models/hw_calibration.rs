//! Calibrating Hull-White's volatility to a co-terminal swaption strip — flat,
//! by least squares, or as a piecewise-constant term, bootstrapped exactly.
//!
//! The strip a callable bond implies — one ATM payer swaption per exercisable
//! call date, expiring at the call and running to the bond's maturity — is
//! priced two ways: the **market leg** from a quoted normal volatility through
//! Bachelier, the **model leg** under Hull-White through Jamshidian. The fit
//! minimizes the squared price differences over σ.
//!
//! It is a one-parameter least
//! squares: one unknown, and a residual vector whose derivative comes from a
//! single `FirstOrderForward` seed on σ — every model price and its ∂/∂σ in one forward
//! pass, nothing recorded, a Gauss-Newton step from the two sums. A
//! golden-section search of the same objective takes ~40 evaluations to
//! reach 1e-8; this converges in a handful.
//!
//! What the fit hands back is more than the number. At the optimum the
//! condition `g(σ, ν) = Σ r_i ∂r_i/∂σ = 0` defines σ implicitly in the quotes,
//! so `∂σ/∂ν_i` is available from quantities the passes already hold — and that
//! is what turns the σ row of an ordinary risk pass into market vega per quote
//! by arithmetic, with no re-calibration.
//!
//! The **piecewise** shape places one piece on each interval between strip
//! expiries. A point's price depends on the volatility only through the total
//! variance to its expiry, so in expiry order each point fixes exactly one new
//! piece: a one-dimensional monotone solve, and every point repriced. The
//! price Jacobian is then lower-triangular, and the quote sensitivities of
//! every piece follow by forward substitution.

mod joint;
pub use joint::calibrate_hull_white_joint;

use crate::qad::{FirstOrderForward, MultiDirectionForward, SecondOrderForward};

/// The pieces one Jacobian pass seeds at once.
const LANES: usize = 8;
use jiff::civil::Date;

use crate::calibration::CalibrationError;
use crate::core::vocabulary::impl_vocabulary;
use crate::curves::discount::YieldCurve;
use crate::instruments::bonds::CallableBond;
use crate::market::context::{
    CollateralSpec, HullWhiteParameters, RiskFactors, SigmaTerm, hull_white_sigma_label,
    hull_white_sigma_piece_label, swaption_normal_vol_label,
};
use crate::market::risk::{MarketInputId, RiskVector};
use crate::market::store::{MarketContext, SigmaPin};
use crate::models::analytic::{OptionKind, bachelier};
use crate::models::short_rate::payer_swaption;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;

/// One strip point: an ATM payer swaption expiring at `expiry` on an
/// underlying running to `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripPoint {
    /// The option expiry.
    pub expiry: Date,
    /// The end of the underlying swap.
    pub end: Date,
}

/// One instrument's fit quality in the calibration report.
#[derive(Clone, Copy, Debug)]
pub struct InstrumentFit {
    /// The strip point.
    pub point: StripPoint,
    /// The market leg's price.
    pub market: f64,
    /// The model leg's price at the fitted σ.
    pub model: f64,
    /// Implied-normal-vol misfit: `implied(model) − ν_mkt`.
    pub vol_misfit: f64,
}

/// The shape a Hull-White volatility is calibrated in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigmaShape {
    /// One constant σ, fitted by least squares over the strip.
    Flat,
    /// One piece per strip expiry, bootstrapped so every point reprices.
    Piecewise,
}

impl_vocabulary! {
    SigmaShape, "Hull-White sigma shape";
    Flat      => "flat";
    Piecewise => "piecewise";
}

/// The calibration result: the fitted volatility, its sensitivity to every
/// quote, and the per-instrument report.
#[derive(Clone, Debug)]
pub struct CalibratedSigma {
    /// The currency whose parameters were fitted.
    pub currency: Currency,
    /// The fixed or jointly calibrated mean reversion.
    pub mean_reversion: f64,
    /// The shape the fit ran in.
    pub shape: SigmaShape,
    /// The fitted volatility: flat, or one piece per strip expiry.
    pub sigma: SigmaTerm<f64>,
    /// The date each piece ends on — the strip expiries, in order; empty for
    /// a flat fit.
    pub piece_ends: Vec<Date>,
    /// `∂σ_j/∂ν_i`: one row per piece (a single row for a flat fit), one
    /// column per strip quote in the order of [`fits`](Self::fits).
    pub d_sigma_d_vol: Vec<Vec<f64>>,
    /// Joint fits only, the derivative of mean reversion per normal quote.
    pub d_mean_reversion_d_vol: Option<Vec<f64>>,
    /// One row per strip instrument — in expiry order for a piecewise fit.
    pub fits: Vec<InstrumentFit>,
    /// How many strip pricings the fit took, for the record.
    pub evaluations: usize,
    /// The strip points whose vol no pinned quote supplied, read at the money
    /// off the currency's swaption surface instead. Their columns of
    /// [`d_sigma_d_vol`](Self::d_sigma_d_vol) are sensitivities to a surface
    /// read, not to a quote, so no quote sensitivity is reported for them.
    pub surface_points: Vec<StripPoint>,
}

impl CalibratedSigma {
    /// The fitted σ of a flat fit, `None` for a piecewise one.
    #[must_use]
    pub fn flat(&self) -> Option<f64> {
        match self.sigma {
            SigmaTerm::Flat(sigma) => Some(sigma),
            SigmaTerm::Pieces { .. } => None,
        }
    }

    /// The exogenous label each piece is pinned under, in piece order — the
    /// flat label alone for a flat fit.
    #[must_use]
    pub fn labels(&self) -> Vec<String> {
        match self.shape {
            SigmaShape::Flat => vec![hull_white_sigma_label(self.currency)],
            SigmaShape::Piecewise => self
                .piece_ends
                .iter()
                .map(|end| hull_white_sigma_piece_label(self.currency, *end))
                .collect(),
        }
    }
}

/// The upper σ bracket — far above any plausible short-rate volatility.
pub(crate) const SIGMA_HI: f64 = 0.5;

/// Act/365F year fraction — the strip's time metric.
fn yf(from: Date, to: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(from, to)
}

/// The co-terminal ATM strip a callable bond implies: one point per
/// **exercisable** entry strictly inside `(valuation, maturity)` — expiry at the
/// call date, underlying to the bond's maturity. Make-whole entries are
/// skipped; duplicate dates dedup.
#[must_use]
pub fn strip_from_callable(bond: &CallableBond, valuation: Date) -> Vec<StripPoint> {
    let maturity = bond.bond.maturity();
    let mut points: Vec<StripPoint> = bond
        .schedule
        .iter()
        .filter(|c| !c.price.is_make_whole() && c.date > valuation && c.date < maturity)
        .map(|c| StripPoint {
            expiry: c.date,
            end: maturity,
        })
        .collect();
    points.sort_by_key(|p| p.expiry);
    points.dedup();
    points
}

/// The calibration underlying at one strip point: annual fixed periods between
/// expiry and end on Act/365F dates. Convention-lean by design, and identical
/// on the market and model legs, so the fit compares like with like.
struct Underlying {
    expiry: Date,
    pay_dates: Vec<Date>,
    accruals: Vec<f64>,
    /// Option life in years.
    life: f64,
}

// Period counts and day offsets: a tenor rounds to a handful of periods and a
// year fraction to a day count in the thousands — no cast here can truncate or
// wrap, and a checked conversion would obscure the schedule arithmetic.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn underlying(valuation: Date, point: StripPoint) -> Underlying {
    let expiry_years = yf(valuation, point.expiry);
    let tenor_years = yf(point.expiry, point.end);
    let date_at = |years: f64| valuation + jiff::Span::new().days((years * 365.0).round() as i64);
    let n = (tenor_years.round() as usize).max(1);
    let mut pay_dates = Vec::with_capacity(n);
    let mut accruals = Vec::with_capacity(n);
    let mut prev = point.expiry;
    for i in 1..=n {
        let date = if i == n {
            point.end
        } else {
            date_at(expiry_years + tenor_years * i as f64 / n as f64)
        };
        accruals.push(yf(prev, date));
        pay_dates.push(date);
        prev = date;
    }
    Underlying {
        expiry: point.expiry,
        pay_dates,
        accruals,
        life: expiry_years,
    }
}

/// The ATM forward swap rate and annuity of `u`, passive (they set the strike
/// and the market leg's scale; neither carries the fit's derivative).
fn atm_forward(
    curve: &dyn YieldCurve<f64>,
    u: &Underlying,
) -> Result<(f64, f64), CalibrationError> {
    let mut annuity = 0.0;
    for (date, tau) in u.pay_dates.iter().zip(&u.accruals) {
        annuity += tau * curve.discount(*date)?;
    }
    let p_start = curve.discount(u.expiry)?;
    let p_end = curve.discount(*u.pay_dates.last().expect("non-empty underlying"))?;
    Ok(((p_start - p_end) / annuity, annuity))
}

/// `φ(0)`: the ATM Bachelier price per unit annuity is `ν·√T·φ(0)`.
const PHI_0: f64 = 0.398_942_280_401_432_7;

/// Fits σ in `shape` to the strip `bond` implies, against `market`'s discount
/// curve and its pinned normal-vol quotes, with `mean_reversion` exogenous.
///
/// The strip is [`strip_from_callable`]'s, and the fit is
/// [`calibrate_hull_white_to_strip`] on it: a caller with a strip of their
/// own — co-terminal or not — needs no callable bond to imply it.
///
/// # Errors
/// [`CalibrationError::EmptyStrip`] for a bond with nothing exercisable;
/// otherwise as [`calibrate_hull_white_to_strip`].
pub fn calibrate_hull_white(
    market: &MarketContext,
    bond: &CallableBond,
    mean_reversion: f64,
    shape: SigmaShape,
) -> Result<CalibratedSigma, CalibrationError> {
    let factors = RiskFactors::discounted_by(&bond.collateral);
    let passive_lift = market.lift::<f64>();
    let passive = market.view(&passive_lift)?;
    let valuation = passive.resolve(&factors)?.disc.reference_date();
    let strip = strip_from_callable(bond, valuation);
    calibrate_hull_white_to_strip(
        market,
        bond.bond.currency,
        &bond.collateral,
        &strip,
        mean_reversion,
        shape,
    )
}

/// Fits σ in `shape` to an explicit swaption `strip`, against `market`'s
/// discount curve under `collateral` and its pinned normal-vol quotes, with
/// `mean_reversion` exogenous.
///
/// Each point is an ATM payer swaption on `currency`'s surface, its quote
/// read from the label [`swaption_normal_vol_label`] gives it. The callable
/// entry point wraps this with the strip the bond implies; here the strip is
/// the caller's, so a calibration can be driven by a chosen set of swaptions
/// rather than by an instrument that happens to imply them.
///
/// # Errors
/// [`CalibrationError::EmptyStrip`] for an empty strip;
/// [`CalibrationError::MissingQuote`] naming the first unpinned label;
/// [`CalibrationError::StripNoConvergence`] and
/// [`CalibrationError::SigmaAtBracketEdge`] from the solve; for the piecewise
/// shape [`CalibrationError::DuplicateStripExpiry`] and
/// [`CalibrationError::InfeasibleTerm`]; pricing and curve errors otherwise.
pub fn calibrate_hull_white_to_strip(
    market: &MarketContext,
    currency: Currency,
    collateral: impl Into<CollateralSpec>,
    strip: &[StripPoint],
    mean_reversion: f64,
    shape: SigmaShape,
) -> Result<CalibratedSigma, CalibrationError> {
    let collateral = &collateral.into();
    if shape == SigmaShape::Piecewise {
        return calibrate_piecewise(market, currency, collateral, strip, mean_reversion);
    }
    let factors = RiskFactors::discounted_by(collateral);

    // The passive view: strike, annuity and the market leg.
    let passive_lift = market.lift::<f64>();
    let passive = market.view(&passive_lift)?;
    let passive_disc = passive.resolve(&factors)?.disc;
    let valuation = passive_disc.reference_date();

    if strip.is_empty() {
        return Err(CalibrationError::EmptyStrip);
    }
    let MarketLegs {
        underlyings,
        forwards,
        annuities,
        quotes,
        markets,
        surface_points,
    } = market_legs(&passive, &passive_disc, currency, valuation, strip)?;

    // The forward-mode view: the curve lifted passively into FirstOrderForward (zero
    // derivatives), σ seeded — every model price arrives with its ∂/∂σ.
    let forward_lift = market.lift::<FirstOrderForward<f64>>();
    let forward = market.view(&forward_lift)?;
    let forward_disc = forward.resolve(&factors)?.disc;
    let mut evaluations = 0usize;
    let mut model_prices = |sigma: f64| -> Result<Vec<FirstOrderForward<f64>>, CalibrationError> {
        evaluations += 1;
        let params = HullWhiteParameters::flat(
            FirstOrderForward::from(mean_reversion),
            FirstOrderForward::with_derivative(sigma, 1.0),
        );
        underlyings
            .iter()
            .zip(&forwards)
            .map(|(u, fwd)| {
                payer_swaption(
                    &params,
                    &forward_disc,
                    u.expiry,
                    &u.pay_dates,
                    &u.accruals,
                    *fwd,
                )
                .map_err(CalibrationError::Curve)
            })
            .collect()
    };

    let sigma = gauss_newton(&mut model_prices, &markets)?;

    // The implicit derivatives, from a second-order pass at the optimum:
    //   g(σ, ν) = Σ r_i J_i,  ∂g/∂σ = Σ (J_i² + r_i ∂²model_i/∂σ²),
    //   ∂g/∂ν_j = J_j · ∂r_j/∂ν_j = −J_j · annuity_j·√T_j·φ(0)  (ATM Bachelier vega),
    //   ∂σ/∂ν_j = −(∂g/∂ν_j)/(∂g/∂σ).
    let second_lift = market.lift::<SecondOrderForward<f64>>();
    let second = market.view(&second_lift)?;
    let second_disc = second.resolve(&factors)?.disc;
    let params2 = HullWhiteParameters::flat(
        SecondOrderForward::from(mean_reversion),
        SecondOrderForward::with_derivatives(sigma, 1.0, 0.0),
    );
    let mut dg_dsigma = 0.0;
    let mut js = Vec::with_capacity(strip.len());
    let mut fits = Vec::with_capacity(strip.len());
    for (((u, fwd), m), (point, (annuity, quote))) in underlyings
        .iter()
        .zip(&forwards)
        .zip(&markets)
        .zip(strip.iter().zip(annuities.iter().zip(&quotes)))
    {
        let p = payer_swaption(
            &params2,
            &second_disc,
            u.expiry,
            &u.pay_dates,
            &u.accruals,
            *fwd,
        )?;
        let r = p.value() - m;
        let j = p.first_derivative();
        dg_dsigma += j * j + r * p.second_derivative();
        js.push((j, annuity * u.life.sqrt() * PHI_0));
        let implied = p.value() / (annuity * u.life.sqrt() * PHI_0);
        fits.push(InstrumentFit {
            point: *point,
            market: *m,
            model: p.value(),
            vol_misfit: implied - quote,
        });
    }
    let d_sigma_d_vol = js.iter().map(|(j, vega)| j * vega / dg_dsigma).collect();

    Ok(CalibratedSigma {
        currency,
        mean_reversion,
        shape: SigmaShape::Flat,
        sigma: SigmaTerm::Flat(sigma),
        piece_ends: Vec::new(),
        d_sigma_d_vol: vec![d_sigma_d_vol],
        d_mean_reversion_d_vol: None,
        fits,
        evaluations,
        surface_points,
    })
}

/// A strip point's normal vol, and whether the surface supplied it: the flat
/// vol pinned under the point's label where one is, else the at-the-money vol
/// the currency's swaption surface reads at the point's expiry and tenor. A
/// lognormal surface's read is its at-the-money normal equivalent, the vol
/// whose Bachelier price is the Black one: `F·(2N(σ√T/2) − 1) / (√T·φ(0))`.
///
/// # Errors
/// [`CalibrationError::MissingQuote`] naming the label where neither is held;
/// [`CalibrationError::SurfaceNotNormal`] for a lognormal surface over a
/// forward that is not positive, where Black has no price.
fn strip_vol(
    passive: &crate::market::store::MarketView<'_, f64>,
    currency: Currency,
    point: StripPoint,
    u: &Underlying,
    forward: f64,
) -> Result<(f64, bool), CalibrationError> {
    let label = swaption_normal_vol_label(currency, point.expiry, point.end);
    if let Some(vol) = passive.pinned_input(&label) {
        return Ok((vol, false));
    }
    let Ok(surface) = passive.swaption_vol_view(currency) else {
        return Err(CalibrationError::MissingQuote { label });
    };
    let lognormal = surface.convention() == crate::marketdata::rate_vol::VolConvention::Lognormal;
    if lognormal && forward <= 0.0 {
        return Err(CalibrationError::SurfaceNotNormal { currency });
    }
    let vol = surface
        .vol_at(u.life, yf(point.expiry, point.end), forward, forward)
        .map_err(|e| {
            crate::market::context::PricingError::MarketData(
                crate::marketdata::MarketDataError::from(e),
            )
        })?;
    Ok((
        if lognormal {
            normal_equivalent(forward, vol, u.life)
        } else {
            vol
        },
        true,
    ))
}

/// The normal vol whose at-the-money Bachelier price is Black's at `vol`.
fn normal_equivalent(forward: f64, vol: f64, life: f64) -> f64 {
    let root_t = life.sqrt();
    forward * (2.0 * crate::models::credit::norm_cdf(vol * root_t / 2.0) - 1.0) / (root_t * PHI_0)
}

/// The strip's market legs: per point its underlying, ATM forward, annuity,
/// quote and Bachelier price, against the passive view.
struct MarketLegs {
    underlyings: Vec<Underlying>,
    forwards: Vec<f64>,
    annuities: Vec<f64>,
    quotes: Vec<f64>,
    markets: Vec<f64>,
    surface_points: Vec<StripPoint>,
}

fn market_legs(
    passive: &crate::market::store::MarketView<'_, f64>,
    passive_disc: &dyn YieldCurve<f64>,
    currency: Currency,
    valuation: Date,
    strip: &[StripPoint],
) -> Result<MarketLegs, CalibrationError> {
    let underlyings: Vec<Underlying> = strip.iter().map(|p| underlying(valuation, *p)).collect();
    let mut legs = MarketLegs {
        underlyings: Vec::new(),
        forwards: Vec::with_capacity(strip.len()),
        annuities: Vec::with_capacity(strip.len()),
        quotes: Vec::with_capacity(strip.len()),
        markets: Vec::with_capacity(strip.len()),
        surface_points: Vec::new(),
    };
    for (point, u) in strip.iter().zip(&underlyings) {
        let (fwd, annuity) = atm_forward(passive_disc, u)?;
        let (vol, from_surface) = strip_vol(passive, currency, *point, u, fwd)?;
        if from_surface {
            legs.surface_points.push(*point);
        }
        legs.markets
            .push(annuity * bachelier(fwd, fwd, vol, u.life, OptionKind::Put));
        legs.forwards.push(fwd);
        legs.annuities.push(annuity);
        legs.quotes.push(vol);
    }
    legs.underlyings = underlyings;
    Ok(legs)
}

/// The piecewise shape: one piece per strip expiry, solved in expiry order so
/// each point fixes exactly its own piece and reprices.
// The bootstrap reads `values[..=k]`, `ends[..=k]` and the column `j` together
// per point, so the indices are the loop variables.
#[allow(clippy::needless_range_loop, clippy::too_many_lines)]
fn calibrate_piecewise(
    market: &MarketContext,
    currency: Currency,
    collateral: &CollateralSpec,
    strip: &[StripPoint],
    mean_reversion: f64,
) -> Result<CalibratedSigma, CalibrationError> {
    let factors = RiskFactors::discounted_by(collateral);
    let passive_lift = market.lift::<f64>();
    let passive = market.view(&passive_lift)?;
    let passive_disc = passive.resolve(&factors)?.disc;
    let valuation = passive_disc.reference_date();

    if strip.is_empty() {
        return Err(CalibrationError::EmptyStrip);
    }
    let mut strip = strip.to_vec();
    strip.sort_by_key(|p| p.expiry);
    if let Some(w) = strip.windows(2).find(|w| w[0].expiry == w[1].expiry) {
        return Err(CalibrationError::DuplicateStripExpiry {
            expiry: w[0].expiry,
        });
    }
    let legs = market_legs(&passive, &passive_disc, currency, valuation, &strip)?;
    let n = strip.len();
    let ends: Vec<f64> = strip.iter().map(|p| yf(valuation, p.expiry)).collect();

    let forward_lift = market.lift::<FirstOrderForward<f64>>();
    let forward = market.view(&forward_lift)?;
    let forward_disc = forward.resolve(&factors)?.disc;
    let mut evaluations = 0usize;
    // The parameters of the last point priced, kept: a point's Newton steps
    // reprice it under the same piece ends with new values, which are
    // written over the old ones — checked as `SigmaTerm::pieces` checks
    // them — rather than built into fresh lists per step.
    let mut kept: Option<HullWhiteParameters<FirstOrderForward<f64>>> = None;
    // Point `k` priced under pieces `values[..=k]` with piece `seed` seeded.
    let mut price = |k: usize,
                     values: &[f64],
                     seed: usize|
     -> Result<FirstOrderForward<f64>, CalibrationError> {
        evaluations += 1;
        let seeded = |(j, v): (usize, &f64)| {
            if j == seed {
                FirstOrderForward::with_derivative(*v, 1.0)
            } else {
                FirstOrderForward::from(*v)
            }
        };
        let reusable = matches!(
            &kept,
            Some(HullWhiteParameters {
                sigma: SigmaTerm::Pieces { values: held, .. },
                ..
            }) if held.len() == k + 1
        );
        if reusable {
            if values[..=k].iter().any(|v| !v.is_finite() || *v < 0.0) {
                return Err(crate::curves::discount::CurveError::Malformed(
                    "Hull-White volatility must be finite and non-negative",
                )
                .into());
            }
            if let Some(HullWhiteParameters {
                sigma: SigmaTerm::Pieces { values: held, .. },
                ..
            }) = &mut kept
            {
                for (slot, piece) in held.iter_mut().zip(values[..=k].iter().enumerate()) {
                    *slot = seeded(piece);
                }
            }
        } else {
            kept = Some(HullWhiteParameters {
                mean_reversion: FirstOrderForward::from(mean_reversion),
                sigma: SigmaTerm::pieces(
                    ends[..=k].to_vec(),
                    values[..=k].iter().enumerate().map(seeded).collect(),
                )?,
            });
        }
        let params = kept.as_ref().expect("set above");
        let u = &legs.underlyings[k];
        Ok(payer_swaption(
            params,
            &forward_disc,
            u.expiry,
            &u.pay_dates,
            &u.accruals,
            legs.forwards[k],
        )?)
    };

    let mut values = vec![0.0_f64; n];
    for k in 0..n {
        let target = legs.markets[k];
        // The earlier pieces alone already carry variance to this expiry: at a
        // zero piece the model price is the least this point can be.
        values[k] = 0.0;
        let floor = price(k, &values, k)?.value();
        if floor > target * (1.0 + 1e-12) + 1e-16 {
            return Err(CalibrationError::InfeasibleTerm {
                expiry: strip[k].expiry,
                end: strip[k].end,
            });
        }
        values[k] = SIGMA_HI;
        if price(k, &values, k)?.value() < target {
            return Err(CalibrationError::SigmaAtBracketEdge { sigma: SIGMA_HI });
        }
        // Newton on the monotone price, from the previous piece; a step
        // leaving the bracket hands over to bisection.
        let (mut lo, mut hi) = (0.0_f64, SIGMA_HI);
        let mut sigma = if k == 0 {
            0.01
        } else {
            values[k - 1].max(1e-4)
        };
        let mut converged = false;
        for _ in 0..100 {
            values[k] = sigma;
            let p = price(k, &values, k)?;
            let r = p.value() - target;
            if r == 0.0 {
                converged = true;
                break;
            }
            if r > 0.0 {
                hi = sigma;
            } else {
                lo = sigma;
            }
            let slope = p.first_derivative();
            let newton = sigma - r / slope;
            let next = if slope > 0.0 && newton >= lo && newton <= hi {
                newton
            } else {
                f64::midpoint(lo, hi)
            };
            if (next - sigma).abs() <= 1e-15 * sigma.max(1e-3) {
                sigma = next;
                converged = true;
                break;
            }
            sigma = next;
        }
        if !converged {
            return Err(CalibrationError::StripNoConvergence {
                residual: (price(k, &values, k)?.value() - target).abs(),
            });
        }
        values[k] = sigma;
    }

    // The lower-triangular price Jacobian J[k][j] = ∂P_k/∂σ_j: point `k`'s
    // row from one pass per block of `LANES` pieces, each lane seeding one —
    // the arithmetic a single seed's pass runs, lane by lane — and the report
    // from the pass holding the diagonal.
    let lanes_lift = market.lift::<MultiDirectionForward<f64, LANES>>();
    let lanes = market.view(&lanes_lift)?;
    let lanes_disc = lanes.resolve(&factors)?.disc;
    let mut jacobian = vec![vec![0.0_f64; n]; n];
    let mut fits = Vec::with_capacity(n);
    for k in 0..n {
        for block in (0..=k).step_by(LANES) {
            evaluations += 1;
            let seeded: Vec<MultiDirectionForward<f64, LANES>> = values[..=k]
                .iter()
                .enumerate()
                .map(|(j, v)| match j.checked_sub(block) {
                    Some(lane) if lane < LANES => MultiDirectionForward::variable(*v, lane),
                    _ => MultiDirectionForward::constant(*v),
                })
                .collect();
            let params = HullWhiteParameters {
                mean_reversion: MultiDirectionForward::constant(mean_reversion),
                sigma: SigmaTerm::pieces(ends[..=k].to_vec(), seeded)?,
            };
            let u = &legs.underlyings[k];
            let p = payer_swaption(
                &params,
                &lanes_disc,
                u.expiry,
                &u.pay_dates,
                &u.accruals,
                legs.forwards[k],
            )?;
            for (lane, j) in (block..=k).take(LANES).enumerate() {
                jacobian[k][j] = p.first_derivatives()[lane];
            }
            if (block..block + LANES).contains(&k) {
                let vega = legs.annuities[k] * u.life.sqrt() * PHI_0;
                fits.push(InstrumentFit {
                    point: strip[k],
                    market: legs.markets[k],
                    model: p.value(),
                    vol_misfit: p.value() / vega - legs.quotes[k],
                });
            }
        }
    }
    // ∂σ/∂ν = J⁻¹·diag(∂P^mkt/∂ν) by forward substitution, column by quote.
    let mut d_sigma_d_vol = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        let vega_i = legs.annuities[i] * legs.underlyings[i].life.sqrt() * PHI_0;
        for k in i..n {
            let mut rhs = if k == i { vega_i } else { 0.0 };
            for j in i..k {
                rhs -= jacobian[k][j] * d_sigma_d_vol[j][i];
            }
            d_sigma_d_vol[k][i] = rhs / jacobian[k][k];
        }
    }

    Ok(CalibratedSigma {
        currency,
        mean_reversion,
        shape: SigmaShape::Piecewise,
        sigma: SigmaTerm::pieces(ends, values)?,
        piece_ends: strip.iter().map(|p| p.expiry).collect(),
        d_sigma_d_vol,
        d_mean_reversion_d_vol: None,
        fits,
        evaluations,
        surface_points: legs.surface_points,
    })
}

/// Gauss-Newton on σ, clamped to the bracket; a second clamp hands over to a
/// bisection on the gradient, which cannot leave the bracket.
fn gauss_newton<F>(model_prices: &mut F, markets: &[f64]) -> Result<f64, CalibrationError>
where
    F: FnMut(f64) -> Result<Vec<FirstOrderForward<f64>>, CalibrationError>,
{
    let mut sigma = 0.01_f64;
    let mut clamps = 0usize;
    let mut converged = false;
    let mut residual_norm = f64::INFINITY;
    for _ in 0..50 {
        let prices = model_prices(sigma)?;
        let (mut g, mut h, mut norm) = (0.0, 0.0, 0.0);
        for (p, m) in prices.iter().zip(markets) {
            let r = p.value() - m;
            let j = p.first_derivative();
            g += r * j;
            h += j * j;
            norm += r * r;
        }
        residual_norm = norm.sqrt();
        if h == 0.0 {
            break;
        }
        let step = -g / h;
        let proposed = sigma + step;
        let clamped = proposed.clamp(0.0, SIGMA_HI);
        if clamped != proposed {
            clamps += 1;
        }
        if clamps >= 2 {
            sigma = bisect_gradient(model_prices, markets)?;
            converged = true;
            break;
        }
        let moved = (clamped - sigma).abs();
        sigma = clamped;
        if moved < 1e-13 || g.abs() < 1e-18 {
            converged = true;
            break;
        }
    }
    if !converged {
        return Err(CalibrationError::StripNoConvergence {
            residual: residual_norm,
        });
    }
    if sigma <= 1e-12 || sigma >= SIGMA_HI - 1e-12 {
        return Err(CalibrationError::SigmaAtBracketEdge { sigma });
    }
    Ok(sigma)
}

/// Bisection on the least-squares gradient over the bracket — the fallback
/// when Gauss-Newton keeps leaving it.
fn bisect_gradient<F>(model_prices: &mut F, markets: &[f64]) -> Result<f64, CalibrationError>
where
    F: FnMut(f64) -> Result<Vec<FirstOrderForward<f64>>, CalibrationError>,
{
    let gradient = |prices: &[FirstOrderForward<f64>]| -> f64 {
        prices
            .iter()
            .zip(markets)
            .map(|(p, m)| (p.value() - m) * p.first_derivative())
            .sum()
    };
    let (mut lo, mut hi) = (0.0_f64, SIGMA_HI);
    let g_lo = gradient(&model_prices(lo)?);
    for _ in 0..100 {
        let mid = f64::midpoint(lo, hi);
        let g_mid = gradient(&model_prices(mid)?);
        if (g_mid < 0.0) == (g_lo < 0.0) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(f64::midpoint(lo, hi))
}

/// Calibrates and pins: the returned market carries the fitted volatility —
/// flat under `HW-{CCY}-SIGMA`, or one `HW-{CCY}-SIGMA-{expiry}` label per
/// piece — and the exogenous mean reversion under the canonical labels, any
/// label of the other spelling removed, so the callable pricer reads them
/// unchanged.
///
/// # Errors
/// As [`calibrate_hull_white`].
pub fn calibrate_hull_white_and_pin(
    market: &MarketContext,
    bond: &CallableBond,
    mean_reversion: f64,
    shape: SigmaShape,
) -> Result<(MarketContext, CalibratedSigma), CalibrationError> {
    let calibrated = calibrate_hull_white(market, bond, mean_reversion, shape)?;
    let pin = match &calibrated.sigma {
        SigmaTerm::Flat(sigma) => SigmaPin::Flat(*sigma),
        SigmaTerm::Pieces { values, .. } => SigmaPin::Dated(
            calibrated
                .piece_ends
                .iter()
                .copied()
                .zip(values.iter().copied())
                .collect(),
        ),
    };
    let pinned = market
        .clone()
        .with_hull_white(calibrated.currency, mean_reversion, pin);
    Ok((pinned, calibrated))
}

/// Market vega per strip quote, as a chain rule on an ordinary risk vector:
/// for each quote, the sum over pieces of the piece's risk row times
/// `∂σ_j/∂ν_i`. Joint fits also include the mean-reversion contribution. Returns an empty
/// vector when the risk pass carried no row for any of the fit's labels.
#[must_use]
pub fn market_vega(calibrated: &CalibratedSigma, risk: &RiskVector) -> Vec<(StripPoint, f64)> {
    let mut labels = calibrated.labels();
    if calibrated.d_mean_reversion_d_vol.is_some() {
        labels.push(crate::market::context::hull_white_mean_reversion_label(
            calibrated.currency,
        ));
    }
    let rows: Vec<Option<f64>> = labels
        .iter()
        .map(|label| {
            risk.entries()
                .iter()
                .find(|e| matches!(&e.id, MarketInputId::Exogenous { label: l } if l == label))
                .map(|e| e.value)
        })
        .collect();
    if rows.iter().all(Option::is_none) {
        return Vec::new();
    }
    calibrated
        .fits
        .iter()
        .enumerate()
        .map(|(i, fit)| {
            let vega = rows
                .iter()
                .zip(
                    calibrated
                        .d_sigma_d_vol
                        .iter()
                        .chain(&calibrated.d_mean_reversion_d_vol),
                )
                .map(|(row, d)| row.unwrap_or(0.0) * d[i])
                .sum();
            (fit.point, vega)
        })
        .collect()
}

#[cfg(test)]
mod normal_equivalent_tests {
    use super::*;

    #[test]
    fn the_normal_equivalent_reprices_black_at_the_money() {
        for (forward, vol, life) in [(0.045, 0.20, 1.0), (0.012, 0.65, 7.5), (0.03, 0.05, 0.25)] {
            let normal = normal_equivalent(forward, vol, life);
            let black =
                crate::models::analytic::black76(forward, forward, vol, life, OptionKind::Put)
                    .expect("a positive forward");
            let bach = bachelier(forward, forward, normal, life, OptionKind::Put);
            assert!(
                (bach - black).abs() < 1e-15,
                "{forward} {vol} {life}: {bach} vs {black}"
            );
        }
    }
}
