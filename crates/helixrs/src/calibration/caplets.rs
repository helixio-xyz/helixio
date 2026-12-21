//! Term-cap volatility stripping and smile construction.

use super::Tolerance;
use crate::core::solve::{SolveFailure, SolveTolerance, brent_monotone};
use crate::core::vocabulary::impl_vocabulary;
use crate::market::context::{Priceable, PricingError};
use jiff::civil::Date;

/// A term cap quote: the cap from the strip's effective date to `termination`,
/// quoted as one flat volatility.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapQuote {
    /// The cap's termination date.
    pub termination: Date,
    /// The flat vol the whole cap is quoted at, in the convention's units.
    pub vol: f64,
}

/// How term cap quotes are turned into caplet vols.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StripScheme {
    /// One caplet vol per interval between consecutive quoted maturities,
    /// each cap solved on its whole value at its own strike.
    #[default]
    ConstantBetweenQuotes,
    /// The caplet-by-caplet strip: the term vol curve is linear in time
    /// through the quotes and extrapolated linearly at both ends, read at each caplet's maturity as the vol of the cap ending
    /// there, and each caplet is solved with the earlier ones fixed. Needs a
    /// common strike, as a strike column of a term vol surface has.
    PerCaplet,
}

impl_vocabulary! {
    StripScheme, "strip scheme";
    ConstantBetweenQuotes => "constant";
    PerCaplet             => "per_caplet";
}

/// Brent halves the bracket at worst; five vols to a 1e-12 step is under
/// fifty halvings.
const STRIP_ITERATION_CAP: usize = 200;

/// The term vol curve read at `t`: linear between quoted maturities, the
/// end segments extended — a term vol surface in time. One quote is a flat
/// curve.
fn term_vol_at(nodes: &[(f64, f64)], t: f64) -> f64 {
    match nodes {
        [] => f64::NAN,
        [(_, v)] => *v,
        _ => {
            let hi = nodes
                .iter()
                .position(|(tk, _)| *tk >= t)
                .unwrap_or(nodes.len() - 1)
                .max(1);
            let ((t0, v0), (t1, v1)) = (nodes[hi - 1], nodes[hi]);
            v0 + (v1 - v0) * (t - t0) / (t1 - t0)
        }
    }
}

/// When a cap's last caplet pays, in years from the valuation date — the
/// maturity its quote is the vol of, rolled as the schedule rolls it.
fn cap_maturity_years(
    cap: &crate::instruments::cap_floor::InterestRateCapFloor,
    view: &crate::market::context::PricingView<'_, f64>,
) -> Result<f64, PricingError> {
    cap.caplets(view)?
        .last()
        .map(|c| c.maturity_years)
        .ok_or_else(|| strip_refusal("strip_caplet_vols over a cap with no caplet"))
}

/// The term vol curve's nodes: each quote at the time its cap actually
/// matures — the last caplet's payment, rolled as the schedule rolls it —
/// so the cap ending there reads its own quote exactly.
fn term_vol_nodes(
    quotes: &[CapQuote],
    build: &dyn Fn(
        Date,
    )
        -> Result<crate::instruments::cap_floor::InterestRateCapFloor, PricingError>,
    view: &crate::market::context::PricingView<'_, f64>,
) -> Result<Vec<(f64, f64)>, PricingError> {
    quotes
        .iter()
        .map(|q| Ok((cap_maturity_years(&build(q.termination)?, view)?, q.vol)))
        .collect()
}

/// The caplet-by-caplet strip: one caplet at a time, the cap ending at
/// each caplet's maturity priced at the term vol interpolated there, the
/// earlier caplets at their stripped vols.
fn strip_per_caplet(
    convention: crate::marketdata::rate_vol::VolConvention,
    caplets: &[crate::market::pricers::Caplet],
    nodes: &[(f64, f64)],
    strike: f64,
    tolerance: SolveTolerance,
) -> Result<Vec<f64>, PricingError> {
    let mut stripped: Vec<f64> = Vec::with_capacity(caplets.len());
    for i in 0..caplets.len() {
        let term = term_vol_at(nodes, caplets[i].maturity_years);
        let target: f64 = caplets[..=i]
            .iter()
            .map(|c| caplet_value(convention, c, strike, term))
            .sum::<Result<f64, _>>()?;
        if target <= 0.0 {
            return Err(strip_refusal("strip_caplet_vols over a cap worth nothing"));
        }
        let settled: f64 = caplets[..i]
            .iter()
            .zip(&stripped)
            .map(|(c, vol)| caplet_value(convention, c, strike, *vol))
            .sum::<Result<f64, _>>()?;
        stripped.push(strip_interval(
            convention,
            &caplets[i..=i],
            strike,
            settled,
            target,
            tolerance,
        )?);
    }
    Ok(stripped)
}

fn strip_refusal(entry_point: &'static str) -> PricingError {
    PricingError::UnsupportedForProduct {
        entry_point,
        product: "InterestRateCapFloor",
    }
}

/// One caplet's discounted value at `vol`, by the convention's kernel.
fn caplet_value(
    convention: crate::marketdata::rate_vol::VolConvention,
    c: &crate::market::pricers::Caplet,
    strike: f64,
    vol: f64,
) -> Result<f64, PricingError> {
    use crate::marketdata::rate_vol::VolConvention;
    use crate::models::analytic::{OptionKind, bachelier, black76};
    // The vol is quoted against the caplet's expiry but earns variance over
    // the caplet's own variance time, which a backward-looking coupon shortens.
    let undiscounted = match convention {
        VolConvention::Normal => {
            bachelier(c.forward, strike, vol, c.variance_years, OptionKind::Call)
        }
        VolConvention::Lognormal => {
            black76(c.forward, strike, vol, c.variance_years, OptionKind::Call).map_err(|_| {
                strip_refusal("a non-positive forward or strike under a lognormal quote")
            })?
        }
    };
    Ok(undiscounted * c.weight)
}

/// The vol of one new interval: the earlier caplets valued at their stripped
/// vols (`settled`), the interval's at the unknown, the sum reaching `target`.
fn strip_interval(
    convention: crate::marketdata::rate_vol::VolConvention,
    interval: &[crate::market::pricers::Caplet],
    strike: f64,
    settled: f64,
    target: f64,
    tolerance: SolveTolerance,
) -> Result<f64, PricingError> {
    use crate::marketdata::rate_vol::VolConvention;
    let (lo, hi) = match convention {
        VolConvention::Normal => (1e-8, 1.0),
        VolConvention::Lognormal => (1e-6, 5.0),
    };
    let mut failed: Option<PricingError> = None;
    let at_vol = |vol: f64| -> f64 {
        match interval
            .iter()
            .map(|c| caplet_value(convention, c, strike, vol))
            .sum::<Result<f64, _>>()
        {
            Ok(v) => (settled + v) / target - 1.0,
            Err(e) => {
                failed.get_or_insert(e);
                f64::NAN
            }
        }
    };
    let solved = brent_monotone(at_vol, lo, hi, 0.0, tolerance, STRIP_ITERATION_CAP);
    if let Some(e) = failed {
        return Err(e);
    }
    match solved {
        Ok(solved) => Ok(solved.value),
        Err(SolveFailure::Unbracketed { .. }) => Err(PricingError::UnbracketedSolve { lo, hi }),
        Err(SolveFailure::Unconverged {
            residual,
            iterations,
        }) => Err(PricingError::SolverUnconverged {
            solver: "strip_caplet_vols",
            residual,
            iterations,
        }),
    }
}

/// Caplet vols from term cap quotes: the surface under which every quoted
/// cap reprices, exactly, at its own strike.
///
/// A term cap is quoted as one flat vol for all its caplets, but the caplets
/// of a longer cap are priced beside those of a shorter one, and the two
/// quotes cannot both be each caplet's vol. The strip holds the caplet vol
/// constant between consecutive cap maturities and solves each interval's
/// vol so that the cap ending there reprices its quote, given the intervals
/// before it. Here each cap is struck at `strike`,
/// or at its own at-the-money rate when none is given — as at-the-money
/// caps are quoted — and priced under the stripped vols at that strike, so
/// the solve is on the cap's whole value, not on an incremental price that
/// a per-cap strike would make meaningless.
///
/// The surface returned carries one expiry node per caplet fixing, each at
/// its interval's vol, on the index tenor; a cap priced off it reads every
/// node exactly, which is what makes the repricing exact rather than
/// interpolated.
///
/// `first_caplet_excluded` builds each cap as the market quotes it — without
/// the first caplet, whose rate is fixed at trade — which is what a term cap
/// vol refers to; `false` strips the whole strip.
///
/// # Errors
/// `UnsupportedForProduct` if the quotes are not ascending, the caps'
/// schedules do not nest, or a cap has no caplet left to strip;
/// `UnbracketedSolve` when a quote is below the intrinsic the earlier
/// intervals already imply — the quotes admit arbitrage; otherwise whatever
/// resolution or the pricer reports.
#[allow(clippy::too_many_arguments)]
pub fn strip_caplet_vols(
    index: &crate::statics::indices::IborIndex,
    effective: Date,
    quotes: &[CapQuote],
    strike: Option<f64>,
    first_caplet_excluded: bool,
    scheme: StripScheme,
    convention: crate::marketdata::rate_vol::VolConvention,
    market: &crate::market::store::MarketContext,
    tolerance: Tolerance,
) -> Result<crate::marketdata::rate_vol::RateVolSurface, PricingError> {
    use crate::instruments::cap_floor::{CapFloorKind, InterestRateCapFloor};
    // The residual is relative to each cap's value, so the calibration
    // tolerance's residual reads as a relative one here.
    let tolerance = SolveTolerance {
        residual: tolerance.residual,
        step: tolerance.step,
    };
    let Some(last) = quotes.last() else {
        return Err(strip_refusal("strip_caplet_vols with no term cap quoted"));
    };
    if quotes
        .windows(2)
        .any(|w| w[1].termination <= w[0].termination)
    {
        return Err(strip_refusal(
            "strip_caplet_vols over term caps not ascending in termination",
        ));
    }
    let build = |termination: Date| {
        let cap = InterestRateCapFloor::new(
            index,
            effective,
            termination,
            1.0,
            strike.unwrap_or(0.0),
            CapFloorKind::Cap,
        )
        .map_err(|_| strip_refusal("strip_caplet_vols over a cap that cannot be built"))?;
        if first_caplet_excluded {
            cap.without_first_caplet()
                .map_err(|_| strip_refusal("strip_caplet_vols over a cap of one caplet, excluded"))
        } else {
            Ok(cap)
        }
    };

    // One resolution, without the surface being built.
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let longest = build(last.termination)?;
    let factors = crate::market::context::RiskFactors::discounted_by(&longest.collateral)
        .projecting(&longest.index);
    let resolved = view.resolve(&factors)?;
    let (expiries, vols) = strip_ladder(
        quotes, strike, scheme, convention, &build, &longest, &resolved, tolerance,
    )?;
    let rows: Vec<Vec<f64>> = vols.iter().map(|v| vec![*v]).collect();
    surface_or_refusal(crate::marketdata::rate_vol::RateVolSurface::new(
        expiries,
        vec![longest.tenor_years],
        &rows,
        convention,
    ))
}

/// Caplet vols from term cap quotes on an **overnight** index at `frequency`:
/// the ladder [`strip_caplet_vols`] strips, over caps whose coupons compound
/// the index's daily prints.
///
/// No first-caplet exclusion: an overnight cap's first coupon is not fixed at
/// trade, it accrues from the effective date, so the market's cap carries it.
///
/// # Errors
/// As [`strip_caplet_vols`].
#[allow(clippy::too_many_arguments)]
pub fn strip_overnight_caplet_vols(
    index: &crate::statics::indices::OvernightIndex,
    effective: Date,
    frequency: crate::Period,
    quotes: &[CapQuote],
    strike: Option<f64>,
    scheme: StripScheme,
    convention: crate::marketdata::rate_vol::VolConvention,
    market: &crate::market::store::MarketContext,
    tolerance: Tolerance,
) -> Result<crate::marketdata::rate_vol::RateVolSurface, PricingError> {
    use crate::instruments::cap_floor::{CapFloorKind, InterestRateCapFloor};
    let tolerance = SolveTolerance {
        residual: tolerance.residual,
        step: tolerance.step,
    };
    let Some(last) = quotes.last() else {
        return Err(strip_refusal(
            "strip_overnight_caplet_vols with no term cap quoted",
        ));
    };
    if quotes
        .windows(2)
        .any(|w| w[1].termination <= w[0].termination)
    {
        return Err(strip_refusal(
            "strip_overnight_caplet_vols over term caps not ascending in termination",
        ));
    }
    let build = |termination: Date| {
        InterestRateCapFloor::on_overnight(
            index,
            effective,
            termination,
            frequency,
            1.0,
            strike.unwrap_or(0.0),
            CapFloorKind::Cap,
        )
        .map_err(|_| strip_refusal("strip_overnight_caplet_vols over a cap that cannot be built"))
    };
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let longest = build(last.termination)?;
    let factors = crate::market::context::RiskFactors::discounted_by(&longest.collateral)
        .projecting(&longest.index);
    let resolved = view.resolve(&factors)?;
    let (expiries, vols) = strip_ladder(
        quotes, strike, scheme, convention, &build, &longest, &resolved, tolerance,
    )?;
    let rows: Vec<Vec<f64>> = vols.iter().map(|v| vec![*v]).collect();
    surface_or_refusal(crate::marketdata::rate_vol::RateVolSurface::new(
        expiries,
        vec![longest.tenor_years],
        &rows,
        convention,
    ))
}

/// Caplet vols from a quoted cap matrix: one smiled surface in which each
/// strike column is the caplet ladder stripped at that strike.
///
/// This is how a cap market is quoted — a grid of flat term vols over
/// `(termination × strike)` — and how it is stripped: each strike column on
/// its own, because a cap at one strike says nothing about a caplet at
/// another, then interpolated across strikes at read time. The
/// caplets' fixings do not depend on the strike, so every column lands on the
/// same expiry nodes and the columns assemble into one surface.
///
/// `vols` carries one row per termination and one entry per strike.
///
/// # Errors
/// `UnsupportedForProduct` if the matrix is ragged, an axis is empty or not
/// ascending, or a column refuses to strip; otherwise whatever resolution,
/// the pricer or the surface reports.
#[allow(clippy::too_many_arguments)]
pub fn strip_caplet_smile(
    index: &crate::statics::indices::IborIndex,
    effective: Date,
    terminations: &[Date],
    strikes: &[f64],
    vols: &[Vec<f64>],
    first_caplet_excluded: bool,
    scheme: StripScheme,
    convention: crate::marketdata::rate_vol::VolConvention,
    market: &crate::market::store::MarketContext,
    tolerance: Tolerance,
) -> Result<crate::marketdata::rate_vol::RateVolSurface, PricingError> {
    use crate::instruments::cap_floor::{CapFloorKind, InterestRateCapFloor};
    let tolerance = SolveTolerance {
        residual: tolerance.residual,
        step: tolerance.step,
    };
    if strikes.is_empty() || terminations.is_empty() {
        return Err(strip_refusal(
            "strip_caplet_smile over an empty termination or strike axis",
        ));
    }
    if strikes.windows(2).any(|w| w[1] <= w[0]) {
        return Err(strip_refusal(
            "strip_caplet_smile over strikes not ascending",
        ));
    }
    if vols.len() != terminations.len() || vols.iter().any(|row| row.len() != strikes.len()) {
        return Err(strip_refusal(
            "strip_caplet_smile needs one row of vols per termination and one vol per strike",
        ));
    }
    let Some(last) = terminations.last() else {
        return Err(strip_refusal("strip_caplet_smile with no term cap quoted"));
    };

    // One resolution for the whole matrix.
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let mut columns: Vec<Vec<f64>> = Vec::with_capacity(strikes.len());
    let mut nodes: Option<Vec<f64>> = None;
    for (j, strike) in strikes.iter().enumerate() {
        let build = |termination: Date| {
            let cap = InterestRateCapFloor::new(
                index,
                effective,
                termination,
                1.0,
                *strike,
                CapFloorKind::Cap,
            )
            .map_err(|_| strip_refusal("strip_caplet_smile over a cap that cannot be built"))?;
            if first_caplet_excluded {
                cap.without_first_caplet().map_err(|_| {
                    strip_refusal("strip_caplet_smile over a cap of one caplet, excluded")
                })
            } else {
                Ok(cap)
            }
        };
        let quotes: Vec<CapQuote> = terminations
            .iter()
            .zip(vols)
            .map(|(termination, row)| CapQuote {
                termination: *termination,
                vol: row[j],
            })
            .collect();
        let longest = build(*last)?;
        let factors = crate::market::context::RiskFactors::discounted_by(&longest.collateral)
            .projecting(&longest.index);
        let resolved = view.resolve(&factors)?;
        let (expiries, stripped) = strip_ladder(
            &quotes,
            Some(*strike),
            scheme,
            convention,
            &build,
            &longest,
            &resolved,
            tolerance,
        )?;
        match &nodes {
            None => nodes = Some(expiries),
            Some(had) => {
                if *had != expiries {
                    return Err(strip_refusal(
                        "strip_caplet_smile over strikes whose caplet ladders differ",
                    ));
                }
            }
        }
        columns.push(stripped);
    }
    let Some(expiries) = nodes else {
        return Err(strip_refusal("strip_caplet_smile stripped no column"));
    };
    let tenor_years =
        InterestRateCapFloor::new(index, effective, *last, 1.0, strikes[0], CapFloorKind::Cap)
            .map_err(|_| strip_refusal("strip_caplet_smile over a cap that cannot be built"))?
            .tenor_years;
    let rows: Vec<Vec<f64>> = (0..expiries.len())
        .map(|i| columns.iter().map(|col| col[i]).collect())
        .collect();
    surface_or_refusal(crate::marketdata::rate_vol::RateVolSurface::smile(
        expiries,
        tenor_years,
        strikes.to_vec(),
        &rows,
        convention,
    ))
}

/// One strike's caplet ladder: the expiry nodes still to fix and the vol at
/// each, under the named scheme.
#[allow(clippy::too_many_arguments)]
fn strip_ladder(
    quotes: &[CapQuote],
    strike: Option<f64>,
    scheme: StripScheme,
    convention: crate::marketdata::rate_vol::VolConvention,
    build: &dyn Fn(
        Date,
    )
        -> Result<crate::instruments::cap_floor::InterestRateCapFloor, PricingError>,
    longest: &crate::instruments::cap_floor::InterestRateCapFloor,
    resolved: &crate::market::context::PricingView<'_, f64>,
    tolerance: SolveTolerance,
) -> Result<(Vec<f64>, Vec<f64>), PricingError> {
    use crate::market::pricers::Caplet;
    if scheme == StripScheme::PerCaplet {
        let Some(k) = strike else {
            return Err(strip_refusal(
                "strip_caplet_vols caplet by caplet needs a common strike",
            ));
        };
        let nodes = term_vol_nodes(quotes, build, resolved)?;
        let caplets = longest.caplets(resolved)?;
        let stripped = strip_per_caplet(convention, &caplets, &nodes, k, tolerance)?;
        return Ok(caplet_nodes(&caplets, &stripped));
    }

    // Each caplet's interval vol, in the longest strip's order.
    let mut stripped: Vec<f64> = Vec::new();
    let mut caplets: Vec<Caplet> = Vec::new();
    for quote in quotes {
        let cap = build(quote.termination)?;
        let k = match strike {
            Some(k) => k,
            None => cap.par_rate(resolved)?,
        };
        let these = cap.caplets(resolved)?;
        // The shorter cap's caplets must be a prefix of this one's.
        if these.len() < caplets.len()
            || these
                .iter()
                .zip(&caplets)
                .any(|(a, b)| a.fixing != b.fixing)
        {
            return Err(strip_refusal(
                "strip_caplet_vols over term caps whose schedules do not nest",
            ));
        }
        if these.len() == caplets.len() {
            return Err(strip_refusal(
                "strip_caplet_vols over a term cap adding no caplet",
            ));
        }
        let target: f64 = these
            .iter()
            .map(|c| caplet_value(convention, c, k, quote.vol))
            .sum::<Result<f64, _>>()?;
        if target <= 0.0 {
            return Err(strip_refusal("strip_caplet_vols over a cap worth nothing"));
        }
        let settled: f64 = these[..caplets.len()]
            .iter()
            .zip(&stripped)
            .map(|(c, vol)| caplet_value(convention, c, k, *vol))
            .sum::<Result<f64, _>>()?;
        let vol = strip_interval(
            convention,
            &these[caplets.len()..],
            k,
            settled,
            target,
            tolerance,
        )?;
        stripped.extend(std::iter::repeat_n(vol, these.len() - caplets.len()));
        caplets = these;
    }

    Ok(caplet_nodes(&caplets, &stripped))
}

/// One node per caplet still to fix, at its interval's vol: the expiries and
/// the vols, a caplet already fixed or sharing an expiry with the node before
/// it dropped.
fn caplet_nodes(
    caplets: &[crate::market::pricers::Caplet],
    stripped: &[f64],
) -> (Vec<f64>, Vec<f64>) {
    let mut expiries: Vec<f64> = Vec::new();
    let mut vols: Vec<f64> = Vec::new();
    for (c, vol) in caplets.iter().zip(stripped) {
        if c.expiry_years <= 0.0 || expiries.last().is_some_and(|last| c.expiry_years <= *last) {
            continue;
        }
        expiries.push(c.expiry_years);
        vols.push(*vol);
    }
    (expiries, vols)
}

/// A built surface, or the market-data refusal it reports.
fn surface_or_refusal(
    built: Result<
        crate::marketdata::rate_vol::RateVolSurface,
        crate::marketdata::rate_vol::RateVolError,
    >,
) -> Result<crate::marketdata::rate_vol::RateVolSurface, PricingError> {
    built.map_err(|e| PricingError::MarketData(crate::marketdata::MarketDataError::from(e)))
}
