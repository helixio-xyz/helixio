//! Shared Hull–White pricing for physically delivered Bermudans.
use super::{
    BermudanSwaption, DEFAULT_STEPS_PER_YEAR, DiscretizedAsset, DiscretizedBermudan,
    HullWhiteLattice, PricingError, PricingRiskFactors, PricingView, Scalar, TimeGrid, YieldCurve,
    hull_white_parameters,
};
use crate::{CalibratedSigma, MarketContext, Priceable, SigmaPin, SigmaTerm, StripPoint};
use jiff::civil::Date;
use std::cell::RefCell;

fn invalid(detail: &str) -> PricingError {
    PricingError::MalformedDeclaration {
        product: "BermudanSwaption",
        detail: detail.into(),
    }
}

/// One contiguous run of optimal exercise nodes. An empty list at a date
/// means continuation at every reachable level. Rates are decimal short rates
/// on the market instantaneous forward plus the Hull–White state and drift correction.
#[derive(Debug, Clone, PartialEq)]
pub struct ExerciseRegion {
    /// Exercise date.
    pub date: Date,
    /// Inclusive short-rate intervals, ascending. Ties continue.
    pub intervals: Vec<(f64, f64)>,
}

/// A market snapshot. Trades share a curve, model and event grid. Rebuild
/// after a market change. Values follow input order, in trade currency.
pub struct BermudanPortfolio {
    tree: HullWhiteLattice<f64>,
    trades: Vec<DiscretizedBermudan<f64>>,
}

// Allocate the requested total number of steps in proportion to elapsed
// time while reserving at least one step for each remaining event.
#[allow(clippy::cast_possible_truncation)] // Rounded civil days and step counts fit i64.
fn event_grid(
    as_of: Date,
    mut anchors: Vec<Date>,
    steps: Option<u32>,
) -> Result<TimeGrid, PricingError> {
    anchors.retain(|d| *d > as_of);
    anchors.sort_unstable();
    anchors.dedup();
    let last = *anchors
        .last()
        .ok_or_else(|| invalid("no future exercise dates"))?;
    let Some(n) = steps else {
        return Ok(TimeGrid::build_with_mandatory(
            as_of,
            last,
            DEFAULT_STEPS_PER_YEAR,
            &anchors,
        )?);
    };
    let years = |d| crate::DayCountFraction::Act365Fixed.year_fraction(as_of, d);
    let total = years(last);
    if (n as usize) < anchors.len() || n > 2048 || f64::from(n) > (total * 365.).round() {
        return Err(invalid(
            "steps must cover every event and cannot exceed 2048 or the calendar days to final exercise",
        ));
    }
    let mut dates = vec![as_of];
    let mut times = vec![0.];
    let mut previous = 0;
    for (i, &date) in anchors.iter().enumerate() {
        let t = years(date);
        let start = times[previous];
        let count = |x: f64| usize::try_from(x.round() as i64).unwrap_or_default();
        let lower = (previous + 1).max((n as usize).saturating_sub(count((total - t) * 365.)));
        let upper =
            (n as usize - (anchors.len() - 1 - i)).min(previous + count((t - start) * 365.));
        let end = count(f64::from(n) * t / total).clamp(lower, upper);
        let width = u32::try_from(end - previous).map_err(|_| invalid("invalid grid width"))?;
        for j in 1..width {
            let at = start + (t - start) * f64::from(j) / f64::from(width);
            times.push(at);
            dates.push(as_of + jiff::Span::new().days((365. * at).round() as i64));
        }
        dates.push(date);
        times.push(t);
        previous = end;
    }
    Ok(TimeGrid { dates, times })
}

impl BermudanPortfolio {
    /// Prepare a portfolio on the union of exercise and fixed payment dates.
    /// None selects the native 50 steps per year, rounded up per event gap.
    ///
    /// # Errors
    /// Empty or expired portfolios, incompatible currencies or collateral,
    /// invalid step counts, missing inputs and curve errors.
    pub fn new(
        market: &MarketContext,
        options: &[&BermudanSwaption],
        steps: Option<u32>,
    ) -> Result<Self, PricingError> {
        let first = options.first().ok_or_else(|| invalid("empty portfolio"))?;
        let cash = &first.underlying;
        let lift = market.lift::<f64>();
        let view = market.view(&lift)?;
        let base = view.resolve(&first.risk_factors()?)?;
        let params = hull_white_parameters(&base, "BermudanSwaption")?;
        let mut dates = Vec::new();
        for trade in options {
            let u = &trade.underlying;
            if u.currency() != cash.currency() || u.collateral() != cash.collateral() {
                return Err(invalid(
                    "a shared tree needs one currency and one collateral curve",
                ));
            }
            dates.extend_from_slice(&trade.exercise_dates);
        }
        let last = *dates
            .iter()
            .max()
            .ok_or_else(|| invalid("missing exercise dates"))?;
        for trade in options {
            dates.extend(
                trade
                    .underlying
                    .fixed_periods()
                    .into_iter()
                    .map(|(_, d, _)| d)
                    .filter(|d| *d < last),
            );
        }
        let grid = event_grid(base.as_of, dates, steps)?;
        let trades = options
            .iter()
            .map(|option| {
                let pricing = view.resolve(&option.risk_factors()?)?;
                DiscretizedBermudan::assemble(option, &grid, &pricing, &params)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if grid.n_steps() > 2048 {
            return Err(invalid(
                "shared tree exceeds 2048 steps, specify a smaller step count",
            ));
        }
        let tree = HullWhiteLattice::build(params, grid, &base.disc)?;
        Ok(Self { tree, trades })
    }

    /// Number of time intervals through the last exercise.
    #[must_use]
    pub fn n_steps(&self) -> usize {
        self.tree.grid().n_steps()
    }

    /// Price one position by zero-based index on the prepared tree.
    #[must_use]
    pub fn npv(&self, index: usize) -> Option<f64> {
        self.trades
            .get(index)
            .map(|asset| self.tree.rollback(asset, 0.))
    }

    /// Price the whole portfolio on one fitted tree.
    #[must_use]
    pub fn prices(&self) -> Vec<f64> {
        self.trades
            .chunks(8)
            .flat_map(|tile| match tile.len() {
                1 => vec![self.tree.rollback(&tile[0], 0.)],
                2 => self.tree.rollback_batch::<_, 2>(tile),
                3 | 4 => self.tree.rollback_batch::<_, 4>(tile),
                _ => self.tree.rollback_batch::<_, 8>(tile),
            })
            .collect()
    }

    /// Exercise regions for one trade. None means an invalid trade index.
    #[must_use]
    pub fn exercise_regions(&self, index: usize) -> Option<Vec<ExerciseRegion>> {
        let trace = Trace {
            asset: self.trades.get(index)?,
            rows: RefCell::new(Vec::new()),
        };
        self.tree.rollback(&trace, 0.);
        let mut rows = trace.rows.into_inner();
        rows.reverse();
        Some(rows)
    }
}

struct Trace<'a> {
    asset: &'a DiscretizedBermudan<f64>,
    rows: RefCell<Vec<ExerciseRegion>>,
}
impl DiscretizedAsset<f64> for Trace<'_> {
    fn last_step(&self) -> usize {
        self.asset.last
    }
    fn adjust_values(&self, step: usize, tree: &HullWhiteLattice<f64>, values: &mut [f64]) {
        let Some((_, forward, _)) = self.asset.exercises.iter().find(|x| x.0 == step) else {
            return;
        };
        // Invert the same forward shift used by swap_value. The fitted
        // one-step rate reflects rounding grid times to civil discount dates.
        let shift = tree.implied_forward(step) - *forward;
        let continuation = values.to_vec();
        self.asset.adjust_values(step, tree, values);
        let mut intervals = Vec::new();
        let mut run = None;
        for (j, (&v, c)) in tree.levels(step).zip(values.iter().zip(continuation)) {
            if v > c {
                let rate = tree.node_rate(step, j) - shift;
                let (_, end) = run.get_or_insert((rate, rate));
                *end = rate;
            } else if let Some(pair) = run.take() {
                intervals.push(pair);
            }
        }
        intervals.extend(run);
        self.rows.borrow_mut().push(ExerciseRegion {
            date: tree.grid().dates[step],
            intervals,
        });
    }
}

// Exact normal integral of a piecewise linear interpolant with flat tails.
// Integrating interval masses also works when consecutive decisions are close.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)] // Saturating node index, at most 2049 nodes.
fn expectation<R: Scalar>(values: &[R], mean: R, sd: R, spacing: R) -> R {
    let at = |i: usize| spacing * (i as f64 - ((values.len() - 1) / 2) as f64);
    if sd.value() <= 0. || spacing.value() <= 0. {
        let j = values.len() / 2;
        if spacing.value() <= 0. {
            return values[j];
        }
        let i = (0..values.len())
            .find(|&i| at(i).value() >= mean.value())
            .unwrap_or(values.len());
        return if i == 0 {
            values[0]
        } else if i == values.len() {
            values[i - 1]
        } else {
            values[i - 1] + (values[i] - values[i - 1]) * (mean - at(i - 1)) / spacing
        };
    }
    // Beyond nine conditional standard deviations the omitted tail mass
    // is below 1.2e-19. Retain its endpoint value on both sides.
    let left = mean.value() - 9. * sd.value();
    let first = ((left / spacing.value() + (values.len() / 2) as f64).floor() as usize)
        .min(values.len() - 1);
    let mut z = (at(first) - mean) / sd;
    let mut cdf = z.normal_cdf();
    let mut density = z.normal_density();
    let mut sum = values[first] * cdf;
    for (i, pair) in values.windows(2).enumerate().skip(first) {
        if z.value() > 9. {
            return sum + pair[0] * (R::multiplicative_identity() - cdf);
        }
        let next = (at(i + 1) - mean) / sd;
        let p = next.normal_cdf();
        let pdf = next.normal_density();
        let mass = p - cdf;
        let weight = sd * (density - pdf - z * mass) / spacing;
        sum = sum + pair[0] * mass + (pair[1] - pair[0]) * weight;
        (z, cdf, density) = (next, p, pdf);
    }
    sum + values[values.len() - 1] * (R::multiplicative_identity() - cdf)
}

impl BermudanSwaption {
    /// Integrate continuation under successive exercise-date forward measures.
    /// The grid extends eight state standard deviations on each side, with
    /// linear interpolation and flat tails. Sigma can be flat or piecewise.
    ///
    /// # Errors
    /// Missing inputs, unsupported payoff terms or a half-grid outside 8..=1024.
    pub fn gaussian_npv<R: Scalar>(
        &self,
        view: &PricingView<'_, R>,
        half_grid: u32,
    ) -> Result<R, PricingError> {
        if !(8..=1024).contains(&half_grid) {
            return Err(invalid("Gaussian half-grid must be between 8 and 1024"));
        }
        let Some(grid) = self.exercise_grid(view.as_of)? else {
            return Ok(R::additive_identity());
        };
        let params = hull_white_parameters(view, "BermudanSwaption")?;
        let asset = DiscretizedBermudan::assemble(self, &grid, view, &params)?;
        let mut future = Vec::new();
        let mut future_step = 0;
        let mut spacing = R::additive_identity();
        let width = half_grid as usize;
        for (i, fwd, terms) in asset.exercises.iter().rev() {
            let t = grid.times[*i];
            let var = params.variance(0., t);
            let dx = if var.value() > 0. {
                var.sqrt() * (8. / f64::from(half_grid))
            } else {
                R::additive_identity()
            };
            let u = grid.times[future_step];
            let next = if future.is_empty() {
                None
            } else {
                let b = params.b(t, u);
                let decay = (-params.mean_reversion * (u - t)).exponential();
                let v = params.variance(t, u);
                let sd = if v.value() > 0. {
                    v.sqrt()
                } else {
                    R::additive_identity()
                };
                let df = view.disc.discount(grid.dates[future_step])?
                    / view.disc.discount(grid.dates[*i])?;
                Some((b, decay, sd, df))
            };
            let mut row = Vec::with_capacity(2 * width + 1);
            for j in 0..=2 * half_grid {
                let x = dx * (f64::from(j) - f64::from(half_grid));
                let exercise =
                    asset.swap_value(terms, *fwd + x, R::additive_identity()) * asset.notional;
                let continuation = if let Some((b, decay, sd, df)) = next {
                    let bond = df * (-b * x - var * b * b * 0.5).exponential();
                    bond * expectation(&future, decay * (x + var * b), sd, spacing)
                } else {
                    R::additive_identity()
                };
                row.push(if exercise.value() > continuation.value() {
                    exercise
                } else {
                    continuation
                });
            }
            future = row;
            future_step = *i;
            spacing = dx;
        }
        if future.is_empty() {
            return Ok(R::additive_identity());
        }
        let date = grid.dates[future_step];
        let sd = spacing * (f64::from(half_grid) / 8.);
        Ok(view.disc.discount(date)? * expectation(&future, R::additive_identity(), sd, spacing))
    }

    /// Price and quote vegas per unit normal volatility using the supplied fit.
    /// The model is pinned on a private snapshot. Differentiate the selected
    /// branch at each lattice node, then apply the implicit quote Jacobian.
    /// Surface reads without an explicit quote are omitted.
    ///
    /// # Errors
    /// Incompatible currency or fit dimensions, missing inputs or pricing errors.
    pub fn quote_risk(
        &self,
        market: &MarketContext,
        fit: &CalibratedSigma,
    ) -> Result<(f64, Vec<(StripPoint, f64)>), PricingError> {
        use crate::qad::MultiDirectionForward;
        let pin = match &fit.sigma {
            SigmaTerm::Flat(v) => SigmaPin::Flat(*v),
            SigmaTerm::Pieces { values, .. } => SigmaPin::Dated(
                fit.piece_ends
                    .iter()
                    .copied()
                    .zip(values.iter().copied())
                    .collect(),
            ),
        };
        let n = match &fit.sigma {
            SigmaTerm::Flat(_) => 1,
            SigmaTerm::Pieces { values, .. } => values.len(),
        };
        let rows = fit.d_sigma_d_vol.iter().chain(&fit.d_mean_reversion_d_vol);
        if fit.currency != self.underlying.currency()
            || n == 0
            || fit.fits.is_empty()
            || matches!(fit.sigma, SigmaTerm::Flat(_)) != (fit.shape == crate::SigmaShape::Flat)
            || n != fit.d_sigma_d_vol.len()
            || (fit.shape == crate::SigmaShape::Piecewise
                && (fit.piece_ends.len() != n
                    || fit.piece_ends.windows(2).any(|w| w[0] >= w[1])
                    || fit.piece_ends[0] <= market.reference_date()))
            || rows.clone().any(|r| r.len() != fit.fits.len())
        {
            return Err(invalid("incompatible Hull-White calibration"));
        }
        let pinned = market
            .clone()
            .with_hull_white(fit.currency, fit.mean_reversion, pin);
        let lift = pinned.lift::<MultiDirectionForward<f64, 2>>();
        let mv = pinned.view(&lift)?;
        let factors = self.risk_factors()?;
        let mut v = mv.resolve(&factors)?;
        let params = hull_white_parameters(&v, "BermudanSwaption")?;
        let mut vegas = vec![0.; fit.fits.len()];
        let mut price = 0.;
        let rows: Vec<_> = rows.collect();
        for (block, pair) in rows.chunks(2).enumerate() {
            let mut seeded = params.clone();
            for lane in 0..pair.len() {
                let j = block * 2 + lane;
                let value = if j == n {
                    &mut seeded.mean_reversion
                } else {
                    match &mut seeded.sigma {
                        SigmaTerm::Flat(s) => s,
                        SigmaTerm::Pieces { values, .. } => &mut values[j],
                    }
                };
                *value = MultiDirectionForward::variable(value.value(), lane);
            }
            v.hull_white = Some(seeded);
            let pv = self.npv(&v)?;
            price = pv.value();
            for (derivative, row) in pv.first_derivatives().iter().zip(pair) {
                for (sum, d) in vegas.iter_mut().zip(row.iter()) {
                    *sum += derivative * d;
                }
            }
        }
        Ok((
            price,
            fit.fits
                .iter()
                .map(|p| p.point)
                .zip(vegas)
                .filter(|(point, _)| !fit.surface_points.contains(point))
                .collect(),
        ))
    }
}

impl BermudanSwaption {
    /// NPV, first derivatives along x and y, both diagonal gammas and
    /// mixed gamma. Directions follow MarketView::input_ids, in the native
    /// coordinates of the stored parameters. Exercise decisions are local.
    /// # Errors
    /// Missing inputs, invalid directions or pricing errors.
    pub fn cross_risk(
        &self,
        market: &MarketContext,
        x: &[f64],
        y: &[f64],
    ) -> Result<[f64; 6], PricingError> {
        use crate::qad::SecondOrderForward;
        if x.len() != y.len() || x.iter().chain(y).any(|v| !v.is_finite()) {
            return Err(invalid("directions must be finite and of equal length"));
        }
        let factors = self.risk_factors()?;
        let along = |direction: &[f64]| {
            let lift = market.lift_directional::<SecondOrderForward<f64>>(direction)?;
            let mv = market.view(&lift)?;
            self.npv(&mv.resolve(&factors)?)
        };
        let (a, b) = (along(x)?, along(y)?);
        let total: Vec<_> = x.iter().zip(y).map(|(u, v)| u + v).collect();
        let (xx, yy) = (a.second_derivative(), b.second_derivative());
        let xy = (along(&total)?.second_derivative() - (xx + yy)) * 0.5;
        Ok([
            a.value(),
            a.first_derivative(),
            b.first_derivative(),
            xx,
            yy,
            xy,
        ])
    }
}

impl BermudanPortfolio {
    /// Rebuild one option at each supplied resolution and return its
    /// value and exercise intervals, preserving the requested order.
    /// # Errors
    /// Missing inputs, invalid step counts or empty resolution list.
    pub fn convergence(
        market: &MarketContext,
        option: &BermudanSwaption,
        steps: &[u32],
    ) -> Result<Vec<(u32, f64, Vec<ExerciseRegion>)>, PricingError> {
        if steps.is_empty() {
            return Err(invalid("provide at least one step count"));
        }
        steps
            .iter()
            .map(|&n| {
                let tree = Self::new(market, &[option], Some(n))?;
                Ok((
                    n,
                    tree.npv(0).ok_or_else(|| invalid("missing trade"))?,
                    tree.exercise_regions(0)
                        .ok_or_else(|| invalid("missing exercise regions"))?,
                ))
            })
            .collect()
    }
}
