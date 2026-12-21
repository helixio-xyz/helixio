//! Hazard and density calibration and survival refits.

use super::bootstrap::requoted_calibration_instruments;
use super::pricing::{Stores, view_over};
use super::provenance::ladder_provenance;
use super::sensitivity::{check_quotes, survival_quote_block, survival_upstream_block};
use super::solver::{newton_on_pillar, sweeps_exhausted};
use super::{
    CalibrationError, CalibrationInstrument, PillarSolve, Provenance, QuoteKind, Tolerance,
    Upstream,
};
use crate::curves::discount::{Seedable, YieldCurve};
use crate::curves::family::{Curve, Family};
use crate::curves::interp::Interpolation;
use crate::curves::survival::{DensitySurvival, IsdaSurvival, Survival};
use crate::instruments::AnyInstrument;
use crate::market::context::{PricingView, ResolvedCredit, ResolvedCurve};
use crate::market::pricers::CdsSolveCache;
use crate::market::store::PinnedSurvival;
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::FxRates;
use crate::qad::FirstOrderForward;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::time::period::Period;
use jiff::civil::Date;

/// A credit ladder's calibration instruments, each carrying the tenor it was quoted at.
///
/// A par spread is quoted by tenor, and the standard contract's maturity is
/// that tenor rolled to a 20 June or 20 December, so a calibration instrument handed over as a
/// pillar date alone still says which tenor it is: the one whose standard
/// maturity, from `reference`, is that pillar. A calibration instrument that states a tenor or a
/// label keeps it, and one maturing on no standard date stays unlabelled.
fn quoted_credit_calibration_instruments(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
) -> Vec<CalibrationInstrument> {
    calibration_instruments
        .iter()
        .map(|calibration_instrument| {
            let mut calibration_instrument = calibration_instrument.clone();
            if calibration_instrument.tenor.is_none() && calibration_instrument.label.is_none() {
                calibration_instrument.tenor =
                    standard_cds_tenor(reference, calibration_instrument.pillar);
            }
            calibration_instrument
        })
        .collect()
}

/// The tenor whose standard CDS maturity, traded on `reference`, is `maturity`:
/// whole years where it is one, months otherwise, quarter by quarter out to
/// fifty years. `None` for a maturity on no standard date.
fn standard_cds_tenor(reference: Date, maturity: Date) -> Option<Period> {
    use crate::statics::imm::cds_standard_maturity_months;
    use crate::statics::time::period::PeriodUnit;
    // Standard maturities are semi-annual, so two quarterly tenors share each
    // one; the whole-year or half-year spelling is the one a sheet quotes.
    let months = (1..=100u32)
        .map(|half_years| half_years * 6)
        .chain((1..=200u32).map(|quarters| quarters * 3))
        .find(|months| cds_standard_maturity_months(reference, *months) == maturity)?;
    let months = i32::try_from(months).ok()?;
    Some(if months % 12 == 0 {
        Period::new(months / 12, PeriodUnit::Year)
    } else {
        Period::new(months, PeriodUnit::Month)
    })
}

// --- the credit ladder ---------------------------------------------------------

/// A survival curve solved from credit default swaps: the ISDA
/// piecewise-flat-hazard curve and one solve record per pillar.
#[derive(Clone, Debug)]
pub struct CalibratedSurvival {
    /// The solved curve: one hazard segment per calibration instrument, in solve order.
    pub curve: IsdaSurvival,
    /// One entry per pillar, in solve order.
    pub solves: Vec<PillarSolve>,
    /// The ladder: the calibration instruments and `∂h/∂q`, hazard per unit quote — what a
    /// par-basis reading on the credit axis flips through. Always a ladder:
    /// the ISDA curve records exact adjoints, so nothing is withheld.
    pub provenance: Provenance,
    /// What the curve was solved from, kept so it can be solved again under
    /// another recovery with its quotes held.
    pub refit: std::sync::Arc<SurvivalRefit>,
}

/// The inputs a survival curve was calibrated from, less the recovery and the
/// published data a market carries: enough to solve the same ladder again.
///
/// This is what a **quote-held** recovery sensitivity needs. A recovery move
/// with the curve held changes what a default pays; the market's CDS quotes
/// were struck against the old recovery, so held quotes imply a different
/// curve, and this measure re-solves it.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SurvivalRefit {
    /// The curve's reference date.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub reference: Date,
    /// The discount curve the ladder was priced against.
    pub discount: Curve,
    /// The calibration instruments, in solve order.
    pub calibration_instruments: Vec<CalibrationInstrument>,
    /// How hard each pillar was solved.
    pub tolerance: Tolerance,
    /// The hazard day count.
    pub day_count: DayCountFraction,
    /// The family the ladder was solved in, and is solved in again.
    pub family: SurvivalFamily,
}

/// The parameterisation a credit ladder solves: one segment hazard per calibration instrument
/// (ISDA), or one default density per calibration instrument, the first segment flat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SurvivalFamily {
    /// [`calibrate_survival_on`](crate::calibration::calibrate_survival_on): piecewise-flat hazards.
    Hazard,
    /// [`calibrate_survival_density_on`](crate::calibration::calibrate_survival_density_on): a piecewise-linear default density.
    Density,
}

impl SurvivalRefit {
    /// The same ladder solved again, in the same family, at `recovery`,
    /// against `fixings` and `fx` — pinned with its own ladder and refit.
    ///
    /// # Errors
    /// As [`calibrate_survival_on`](crate::calibration::calibrate_survival_on) or [`calibrate_survival_density_on`](crate::calibration::calibrate_survival_density_on).
    pub fn solve(
        &self,
        recovery: Option<f64>,
        fixings: &FixingStore,
        fx: &FxRates,
    ) -> Result<PinnedSurvival, CalibrationError> {
        let (reference, discount, calibration_instruments) = (
            self.reference,
            &self.discount,
            &self.calibration_instruments,
        );
        let (tolerance, day_count) = (self.tolerance, self.day_count);
        Ok(match self.family {
            SurvivalFamily::Hazard => calibrate_survival(
                reference,
                calibration_instruments,
                discount,
                recovery,
                fixings,
                fx,
                tolerance,
                day_count,
            )?
            .into(),
            SurvivalFamily::Density => calibrate_survival_density(
                reference,
                calibration_instruments,
                discount,
                recovery,
                fixings,
                fx,
                tolerance,
                day_count,
            )?
            .into(),
        })
    }
}

impl SurvivalRefit {
    /// The calibration instruments' quotes, in solve order.
    #[must_use]
    pub fn quotes(&self) -> Vec<f64> {
        self.calibration_instruments
            .iter()
            .map(|r| r.quote)
            .collect()
    }

    /// The same ladder at other quotes, one per calibration instrument in solve order — every
    /// calibration instrument [`requoted`](CalibrationInstrument::requoted), the rest of the refit kept.
    ///
    /// # Errors
    /// [`CalibrationError::Malformed`] when `quotes` does not hold one quote
    /// per calibration instrument, or a calibration instrument cannot be requoted.
    pub fn requoted(&self, quotes: &[f64]) -> Result<Self, CalibrationError> {
        Ok(Self {
            calibration_instruments: requoted_calibration_instruments(
                &self.calibration_instruments,
                quotes,
            )?,
            discount: self.discount.clone(),
            ..*self
        })
    }
}

/// The recovery a seed assumes when neither the contract nor the ladder states
/// one. It shapes where Newton starts and nothing about where it stops: the
/// solve itself prices under the contract's or the ladder's recovery, and a
/// contract that needs one and finds none fails by name.
const SEED_RECOVERY: f64 = 0.4;

/// The hazard a ladder starts from when its first calibration instrument is upfront-quoted, whose
/// quote is not a spread to triangulate from.
const SEED_HAZARD: f64 = 0.01;

/// Calibrates an ISDA survival curve to a ladder of credit default swaps,
/// discounted on a curve already known.
///
/// **The pillar date is the contract's maturity, and it is the caller's.** The
/// ISDA curve holds one constant hazard per segment, right-closed at its pillar
/// and extending past the last, so a contract protecting to pillar `j` reads no
/// hazard beyond `j` and the ladder is triangular: no sweeps, one pass.
///
/// Two quote shapes, no new calibration instrument kind. A **spread-quoted** contract is a
/// [`CalibrationInstrument::par`] built at its running spread with no upfront: the residual is
/// its value, and the quote is verified against its fair spread, which at zero
/// value is the coupon exactly because the risky annuity carries accrual on
/// default. An **upfront-quoted** contract is a [`CalibrationInstrument::priced`] on the contract
/// *without* its upfront, the upfront as the quote and the notional as the money
/// per unit quote, so the residual is the buyer's value less what the buyer
/// would pay — the calibration instrument is stated on the protection buyer's side.
///
/// `recovery` is the entity's market recovery. A contract that fixes its own
/// uses that; one that needs the market's and finds `None` fails through its
/// own error, naming what is missing, rather than solving on a default.
///
/// Each pillar is solved by the same damped Newton step a rate ladder uses —
/// `newton_on_pillar` is one body — seeded on the segment **hazard**. The first
/// pillar starts from the credit triangle, `spread / (1 − recovery)`; each later
/// one from the hazard just solved. The discount curve is lifted passive, so the
/// step is exactly the residual's sensitivity through the survival path, and a
/// calibration instrument the pillar cannot move reports [`CalibrationError::Insensitive`].
///
/// # Errors
/// [`CalibrationError`] if the ladder is malformed, a pillar does not converge,
/// a pillar has no effect on its own instrument, a pillar solves to a negative
/// hazard, or a valuation fails.
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_survival<'a>(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    recovery: Option<f64>,
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    day_count: DayCountFraction,
) -> Result<CalibratedSurvival, CalibrationError> {
    // A quote settles on its spot date whether it came off a market or a bare
    // store, so a solve converts as the market that priced its calibration instruments does.
    let dated = fx.clone().dated(reference);
    let fx = &dated;
    check_credit_ladder(reference, calibration_instruments, recovery)?;
    let ladder = CreditLadder {
        reference,
        discount: discount.into(),
        calibration_instruments,
        recovery,
        fixings,
        fx,
        tolerance,
        day_count,
    };
    let (storage, solves) = ladder.solve_pillars(SurvivalFamily::Hazard)?;
    let (provenance, refit) =
        ladder.read_back(&storage, storage.parameters(), SurvivalFamily::Hazard)?;
    let Survival::Isda(curve) = storage else {
        unreachable!()
    };
    Ok(CalibratedSurvival {
        curve,
        solves,
        provenance,
        refit,
    })
}

/// What a credit ladder was solved against — the part of its inputs its read
/// back needs, whichever family it solved.
struct CreditLadder<'a> {
    reference: Date,
    discount: Upstream<'a>,
    calibration_instruments: &'a [CalibrationInstrument],
    recovery: Option<f64>,
    fixings: &'a FixingStore,
    fx: &'a FxRates,
    tolerance: Tolerance,
    day_count: DayCountFraction,
}

/// Each calibration instrument owns its grid across Newton steps and subsequent sweeps.
/// Read-back and upstream differentiation deliberately use the ordinary pricer.
#[derive(Default)]
struct CalibrationInstrumentCache {
    cds: Option<CdsSolveCache<FirstOrderForward<f64>>>,
    quote_discount: Option<FirstOrderForward<f64>>,
}

fn solve_value(
    calibration_instrument: &CalibrationInstrument,
    view: &PricingView<'_, FirstOrderForward<f64>>,
    credit: ResolvedCredit<'_, FirstOrderForward<f64>>,
    cache: &mut CalibrationInstrumentCache,
) -> Result<FirstOrderForward<f64>, CalibrationError> {
    let (cds, config, factor) = match &*calibration_instrument.instrument {
        AnyInstrument::Cds(c) => (c, crate::IsdaCdsConfig::default(), 1.0),
        AnyInstrument::ConfiguredCds(c) => (&c.trade, c.config, 1.0),
        AnyInstrument::IndexCds(i) => (&i.cds, crate::IsdaCdsConfig::default(), i.index_factor),
        _ => {
            let mut trial = view.clone();
            trial.credit = Some(credit);
            return calibration_instrument.value(&trial);
        }
    };
    let (npv, settlement_df) = cds.solve_value(&view.disc, &credit, config, &mut cache.cds)?;
    let npv = npv * factor;
    if let QuoteKind::Priced {
        settlement: Some(date),
        ..
    } = calibration_instrument.kind
        && date > view.as_of
    {
        let df = if Some(date) == cds.cash_settlement {
            settlement_df
        } else if let Some(df) = cache.quote_discount {
            df
        } else {
            let df = view.disc.discount(date)?;
            cache.quote_discount = Some(df);
            df
        };
        return Ok(npv / df);
    }
    Ok(npv)
}

impl CreditLadder<'_> {
    fn storage(
        &self,
        family: SurvivalFamily,
        values: &[f64],
    ) -> Result<Survival, CalibrationError> {
        let pillars: Vec<_> = self
            .calibration_instruments
            .iter()
            .zip(values)
            .map(|(r, &v)| (r.pillar, v))
            .collect();
        Ok(match family {
            SurvivalFamily::Hazard => {
                Survival::Isda(IsdaSurvival::new(self.reference, &pillars, self.day_count)?)
            }
            SurvivalFamily::Density => Survival::Density(DensitySurvival::flat_first(
                self.reference,
                &pillars,
                self.day_count,
            )?),
        })
    }

    fn discount_params(&self) -> Vec<FirstOrderForward<f64>> {
        // Borrow one passive parameter buffer so cloning a piecewise discount
        // view for a residual does not copy the entire curve.
        let mut discount_params = Vec::with_capacity(self.discount.curve.parameter_count());
        self.discount.curve.for_each_owner(&mut |part| {
            discount_params.extend(
                part.parameters()
                    .iter()
                    .copied()
                    .map(FirstOrderForward::<f64>::from),
            );
        });
        discount_params
    }

    fn fixed_stores<'a>(
        &'a self,
        fixing_params: &'a [FirstOrderForward<f64>],
        fx_params: &'a [FirstOrderForward<f64>],
    ) -> Stores<'a, FirstOrderForward<f64>> {
        Stores {
            fixings: self.fixings,
            fixing_params,
            fx: self.fx,
            fx_params,
            fixed_discount: None,
            fixed_foreign: None,
            inflation: None,
            credit: None,
            collateral: None,
            base_correlation: None,
        }
    }

    /// The pillars solved one by one, each from the one before, on the hazard or density
    /// ladder, one body. A contract pillared on its maturity reads almost
    /// nothing past it, so one pass nearly solves the ladder; but a weekend
    /// maturity's last coupon is observed the day before its Monday payment,
    /// a day into the next segment, so solving that segment moves the calibration instrument
    /// behind it. The pass therefore sweeps again, each pillar from its solved
    /// value, until a sweep takes no step — or `max_sweeps` is spent.
    fn solve_pillars(
        &self,
        family: SurvivalFamily,
    ) -> Result<(Survival, Vec<PillarSolve>), CalibrationError> {
        let (calibration_instruments, recovery, tolerance) =
            (self.calibration_instruments, self.recovery, self.tolerance);
        let (fixings, fx) = (self.fixings, self.fx);
        let constants = |values: &[f64]| {
            values
                .iter()
                .copied()
                .map(FirstOrderForward::constant)
                .collect::<Vec<_>>()
        };
        let fixing_params = constants(fixings.parameters());
        let fx_params = constants(fx.parameters());
        let discount_params = self.discount_params();
        let fixed_discount = ResolvedCurve::substituted(self.discount.curve, &discount_params)?;
        // Discount, FX and fixings stay fixed for the ladder. CDS trials borrow
        // the discount curve and supply only the changing credit view.
        let stores = self.fixed_stores(&fixing_params, &fx_params);
        let view = view_over(fixed_discount, &stores)?;
        let mut caches: Vec<_> = calibration_instruments
            .iter()
            .map(|_| CalibrationInstrumentCache::default())
            .collect();
        let initial = seed_hazard(&calibration_instruments[0], recovery);
        let mut values = vec![initial; calibration_instruments.len()];
        // Dates and segment lengths are invariant. Every Newton valuation
        // substitutes the entire parameter slice over this one template.
        let storage = self.storage(family, &values)?;
        let mut seeded = vec![FirstOrderForward::from(initial); calibration_instruments.len()];
        // One reusable buffer for the completed segments of each hazard trial.
        let mut prefix = if family == SurvivalFamily::Hazard {
            vec![FirstOrderForward::constant(0.); calibration_instruments.len() + 1]
        } else {
            Vec::new()
        };
        let mut solves: Vec<PillarSolve> = Vec::with_capacity(calibration_instruments.len());
        // Sweep 0 is the pass; settled is judged on the parameter, as in
        // `calibrate` — at real notional every re-solve takes a tiny step.
        let mut sweep = 0;
        loop {
            let mut moved = false;
            for (j, calibration_instrument) in calibration_instruments.iter().enumerate() {
                // On the first sweep every segment from this one on starts at the
                // seed: the ones behind are solved, the ones ahead are placeholders,
                // and the curve must still be well-formed. Later sweeps start each
                // pillar where the last left it.
                if sweep == 0 && j > 0 {
                    let start = values[j - 1];
                    values[j..].fill(start);
                    seeded[j..].fill(FirstOrderForward::from(start));
                }
                if let Survival::Density(curve) = &storage {
                    curve.check_survival(&values)?;
                }
                let target = calibration_instrument.target();
                let solved =
                    newton_on_pillar(
                        j,
                        calibration_instrument.pillar,
                        values[j],
                        storage.own_refusal(),
                        tolerance,
                        calibration_instrument.money_scale(),
                        &mut seeded,
                        |xv, seeded| {
                            seeded[j] = <FirstOrderForward<f64> as Seedable>::seed(xv);
                            let mut under_solve = ResolvedCredit::substituted(
                                &storage,
                                seeded,
                                recovery.map(Into::into),
                            )?;
                            under_solve.prepare_hazard_prefix(&mut prefix);
                            Ok(solve_value(
                                calibration_instrument,
                                &view,
                                under_solve,
                                &mut caches[j],
                            )? - target)
                        },
                    )?;
                if solved.x < 0.0 {
                    return Err(CalibrationError::NegativeHazard {
                        pillar: j,
                        date: calibration_instrument.pillar,
                        hazard: solved.x,
                    });
                }
                moved |= (solved.x - values[j]).abs() > tolerance.step;
                values[j] = solved.x;
                // A polishing step may reject its last trial. Carry only the
                // accepted value, with no derivative from the previous calibration instrument.
                seeded[j] = FirstOrderForward::from(solved.x);
                if sweep == 0 {
                    solves.push(PillarSolve::at(j));
                }
                solves[j].absorb(&solved);
            }
            if sweep > 0 && !moved {
                break;
            }
            // Only a re-sweep that moved counts against the budget, as on
            // the rate ladder: the first pass is the solve, not a sweep.
            if sweep > 0 && sweep >= tolerance.max_sweeps {
                // Piecewise-flat hazard is log-linear survival.
                return Err(sweeps_exhausted(
                    Interpolation::LogLinear,
                    sweep,
                    &solves,
                    calibration_instruments,
                    self.reference,
                ));
            }
            sweep += 1;
        }
        Ok((self.storage(family, &values)?, solves))
    }

    /// The solved curve's ladder and refit: every calibration instrument read back and
    /// differentiated at the solution over `params`, checked as a rate
    /// ladder is, and inverted into parameter per unit quote.
    fn read_back(
        &self,
        storage: &Survival,
        params: &[f64],
        family: SurvivalFamily,
    ) -> Result<(Provenance, std::sync::Arc<SurvivalRefit>), CalibrationError> {
        let (read_back, dq, engine) = survival_quote_block(
            self.discount.curve,
            storage,
            params,
            self.recovery,
            self.calibration_instruments,
            self.fixings,
            self.fx,
        )?;
        check_quotes(
            &read_back,
            &dq,
            self.calibration_instruments,
            self.tolerance,
        )?;
        let dq_dz_up = if self.discount.ladder.is_some() {
            survival_upstream_block(
                self.discount.curve,
                storage,
                self.recovery,
                self.calibration_instruments,
                self.fixings,
                self.fx,
            )?
        } else {
            Vec::new()
        };
        let provenance = ladder_provenance(
            &dq,
            &quoted_credit_calibration_instruments(self.reference, self.calibration_instruments),
            engine,
        )?
        .with_upstream(self.discount, &dq_dz_up);
        let refit = SurvivalRefit {
            reference: self.reference,
            discount: self.discount.curve.clone(),
            calibration_instruments: self.calibration_instruments.to_vec(),
            tolerance: self.tolerance,
            day_count: self.day_count,
            family,
        };
        Ok((provenance, std::sync::Arc::new(refit)))
    }
}

/// A credit ladder's shape, checked before any pillar is solved: at least one
/// calibration instrument, pillars strictly increasing from the reference date, and a market
/// recovery where a contract needs one.
fn check_credit_ladder(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    recovery: Option<f64>,
) -> Result<(), CalibrationError> {
    if calibration_instruments.is_empty() {
        return Err(CalibrationError::Malformed(
            "a ladder needs a calibration instrument",
        ));
    }
    let mut settings = None;
    for cfg in calibration_instruments
        .iter()
        .filter_map(|r| r.instrument.cds_config())
    {
        if settings
            .replace(cfg)
            .is_some_and(|previous| previous != cfg)
        {
            return Err(CalibrationError::Malformed(
                "inconsistent CDS settings in one survival ladder",
            ));
        }
    }
    let mut prev = reference;
    for calibration_instrument in calibration_instruments {
        if calibration_instrument.pillar <= prev {
            return Err(CalibrationError::Malformed(
                "pillar dates must strictly increase from the reference date",
            ));
        }
        prev = calibration_instrument.pillar;
    }
    // A ladder builds its view directly rather than resolving it from a
    // market, so the market's own check — that a contract needing the entity's
    // recovery finds one — does not run. Ask here, before any pillar is
    // solved, so the refusal names what is missing rather than what it broke.
    if recovery.is_none() {
        let needs_market = calibration_instruments
            .iter()
            .any(|r| match &*r.instrument {
                AnyInstrument::Cds(c) => c.needs_market_recovery(),
                AnyInstrument::ConfiguredCds(c) => c.trade.needs_market_recovery(),
                AnyInstrument::IndexCds(i) => i.cds.needs_market_recovery(),
                _ => false,
            });
        if needs_market {
            return Err(CalibrationError::Malformed(
                "a calibration_instrument's contract needs the entity's market recovery and the ladder was \
                 given none",
            ));
        }
    }
    Ok(())
}

/// A survival curve solved in default density: one density per pillar, the
/// node at the reference date reading the first pillar's, one solve record
/// per pillar, and the ladder the curve reprices.
#[derive(Clone, Debug)]
pub struct CalibratedDensity {
    /// The solved curve: one density parameter per calibration instrument, the first segment
    /// flat by construction.
    pub curve: DensitySurvival,
    /// One entry per pillar, in solve order.
    pub solves: Vec<PillarSolve>,
    /// The ladder: the calibration instruments and `∂f/∂q`, density per unit quote — what a
    /// par-basis reading on the credit axis flips through. Always a ladder:
    /// survival is affine in the densities, so nothing is withheld.
    pub provenance: Provenance,
    /// What the curve was solved from, kept so it can be solved again — in
    /// density — under another recovery with its quotes held.
    pub refit: std::sync::Arc<SurvivalRefit>,
}

/// Calibrates a default-density survival curve to a ladder of credit default
/// swaps, discounted on a curve already known, the density linear between
/// pillars.
///
/// The same pillar-by-pillar Newton as [`calibrate_survival_on`](crate::calibration::calibrate_survival_on), on the
/// density at each pillar rather than the segment hazard: a contract to
/// pillar `j` reads no density beyond it, so the ladder is triangular. The
/// density at the reference date **is** the first pillar's, so the first
/// segment is flat, and the
/// curve carries one parameter per calibration instrument. The ladder is read back, checked and
/// inverted exactly as the hazard ladder's, so the curve pins with its
/// provenance and its refit.
///
/// # Errors
/// As [`calibrate_survival_on`](crate::calibration::calibrate_survival_on), with a pillar solving to a negative density
/// reported as [`CalibrationError::NegativeHazard`] carrying the density.
#[allow(clippy::too_many_arguments)]
pub(crate) fn calibrate_survival_density<'a>(
    reference: Date,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    recovery: Option<f64>,
    fixings: &FixingStore,
    fx: &FxRates,
    tolerance: Tolerance,
    day_count: DayCountFraction,
) -> Result<CalibratedDensity, CalibrationError> {
    // A quote settles on its spot date whether it came off a market or a bare
    // store, so a solve converts as the market that priced its calibration instruments does.
    let dated = fx.clone().dated(reference);
    let fx = &dated;
    check_credit_ladder(reference, calibration_instruments, recovery)?;
    let ladder = CreditLadder {
        reference,
        discount: discount.into(),
        calibration_instruments,
        recovery,
        fixings,
        fx,
        tolerance,
        day_count,
    };
    let (storage, solves) = ladder.solve_pillars(SurvivalFamily::Density)?;
    let (provenance, refit) =
        ladder.read_back(&storage, storage.parameters(), SurvivalFamily::Density)?;
    let Survival::Density(curve) = storage else {
        unreachable!()
    };
    Ok(CalibratedDensity {
        curve,
        solves,
        provenance,
        refit,
    })
}

/// Where the first pillar's Newton starts: the credit triangle for a spread
/// quote, under the recovery the calibration instrument will price with; a flat guess for an
/// upfront quote, whose number is not a spread.
fn seed_hazard(calibration_instrument: &CalibrationInstrument, recovery: Option<f64>) -> f64 {
    let fixed = match &*calibration_instrument.instrument {
        AnyInstrument::Cds(c) => c.fixed_recovery,
        AnyInstrument::ConfiguredCds(c) => c.trade.fixed_recovery,
        AnyInstrument::IndexCds(i) => i.cds.fixed_recovery,
        _ => None,
    };
    let recovery = fixed.or(recovery).unwrap_or(SEED_RECOVERY);
    match calibration_instrument.kind {
        QuoteKind::Par | QuoteKind::Spread => {
            (calibration_instrument.quote / (1.0 - recovery)).max(SEED_HAZARD)
        }
        QuoteKind::Priced { .. } => SEED_HAZARD,
    }
}

impl crate::IsdaCdsConfig {
    /// Copy a ladder with the same conventions on every single-name contract.
    /// The calibrated recipe stores these requests so every refit and derivative
    /// sees the same settings. A plain CDS calibration instrument comes back as a configured one.
    ///
    /// # Errors
    /// Rejects a calibration instrument that is not a single-name CDS.
    pub fn configure_calibration_instruments(
        self,
        calibration_instruments: &[CalibrationInstrument],
    ) -> Result<Vec<CalibrationInstrument>, CalibrationError> {
        calibration_instruments
            .iter()
            .map(|r| {
                let trade = match &*r.instrument {
                    AnyInstrument::Cds(c) => c,
                    AnyInstrument::ConfiguredCds(c) => &c.trade,
                    _ => {
                        return Err(CalibrationError::Malformed(
                            "cds_config requires single-name CDS calibration instruments",
                        ));
                    }
                };
                Ok(CalibrationInstrument {
                    instrument: std::sync::Arc::new(trade.clone().with_cds_config(self)),
                    ..r.clone()
                })
            })
            .collect()
    }
}
impl SurvivalRefit {
    /// The single-name valuation conventions recorded by the ladder.
    #[must_use]
    pub fn cds_config(&self) -> Option<crate::IsdaCdsConfig> {
        self.calibration_instruments
            .iter()
            .find_map(|r| r.instrument.cds_config())
    }
}
impl CalibratedDensity {
    /// Settings to use when repricing the fitted single-name ladder.
    #[must_use]
    pub fn cds_config(&self) -> Option<crate::IsdaCdsConfig> {
        self.refit.cds_config()
    }
}
impl CalibratedSurvival {
    /// Settings to use when repricing the fitted single-name ladder.
    #[must_use]
    pub fn cds_config(&self) -> Option<crate::IsdaCdsConfig> {
        self.refit.cds_config()
    }
}

/// Calibrates a survival curve on `market` so that every credit calibration instrument prices
/// to zero against `discount`, at `recovery` where one is stated and each
/// calibration instrument's own otherwise, its times measured on `day_count`.
///
/// The market supplies the reference date, the fixings and the FX rates;
/// `options` the tolerance. A survival curve has its own interpolation, so
/// the options' scheme is not read.
///
/// # Errors
/// [`CalibrationError`] if the ladder is malformed, a pillar does not
/// converge, or a valuation fails.
pub fn calibrate_survival_on<'a>(
    market: &crate::market::store::MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    recovery: Option<f64>,
    day_count: DayCountFraction,
    options: &super::solver::CalibrationOptions,
) -> Result<CalibratedSurvival, CalibrationError> {
    calibrate_survival(
        market.reference_date(),
        calibration_instruments,
        discount,
        recovery,
        market.fixings(),
        market.fx(),
        options.tolerance,
        day_count,
    )
}

/// [`calibrate_survival_on`] solving a default-density curve rather than a
/// hazard-rate one.
///
/// # Errors
/// As [`calibrate_survival_on`].
pub fn calibrate_survival_density_on<'a>(
    market: &crate::market::store::MarketContext,
    calibration_instruments: &[CalibrationInstrument],
    discount: impl Into<Upstream<'a>>,
    recovery: Option<f64>,
    day_count: DayCountFraction,
    options: &super::solver::CalibrationOptions,
) -> Result<CalibratedDensity, CalibrationError> {
    calibrate_survival_density(
        market.reference_date(),
        calibration_instruments,
        discount,
        recovery,
        market.fixings(),
        market.fx(),
        options.tolerance,
        day_count,
    )
}
