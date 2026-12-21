//! Quote sheets, recipe binding and calibration from templates.

use super::{
    CalibrationError, CalibrationInstrument, CalibrationOptions, HelperSolve,
    calibrate_curve_helpers,
};
use crate::market::store::MarketContext;
use crate::marketdata::fx::FxRates;
use crate::statics::templates::AnyTemplate;
use crate::statics::time::period::Period;
use jiff::civil::Date;

/// One quote on a sheet: the template it is quoted on, where it sits, and
/// the number — a rate for a deposit or a swap, a price for a future, an
/// outright for an FX swap, a spread for a basis swap.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetEntry {
    /// The template code, in any case.
    pub template: String,
    /// Where the quote sits, in the sheet's spelling.
    pub locator: crate::products::Locator,
    /// The quote in the template's own units.
    pub value: f64,
    /// A rate future's convexity adjustment, as a decimal rate: the curve
    /// fits the futures rate less this. `None` on every other quote, and on a
    /// future read as zero — a statement that future and forward coincide.
    pub convexity: Option<f64>,
}

/// A quote sheet as a desk reads it: entries in sheet order, each a template,
/// a locator and a value. The sheet is the grid — a recipe says which
/// templates build the curve, and the sheet says where.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QuoteSheet {
    entries: Vec<SheetEntry>,
}

impl QuoteSheet {
    /// An empty sheet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// This sheet with `(template, locator, value)` appended.
    #[must_use]
    pub fn with(mut self, template: &str, locator: crate::products::Locator, value: f64) -> Self {
        self.push(template, locator, value);
        self
    }

    /// Appends `(template, locator, value)`.
    pub fn push(&mut self, template: &str, locator: crate::products::Locator, value: f64) {
        self.entries.push(SheetEntry {
            template: template.to_owned(),
            locator,
            value,
            convexity: None,
        });
    }

    /// This sheet with a rate future's `(template, locator, price)` appended,
    /// carrying its convexity adjustment.
    #[must_use]
    pub fn with_convexity(
        mut self,
        template: &str,
        locator: crate::products::Locator,
        price: f64,
        convexity: f64,
    ) -> Self {
        self.push_with_convexity(template, locator, price, convexity);
        self
    }

    /// Appends a rate future's `(template, locator, price)` with its
    /// convexity adjustment, a decimal rate the curve fits the futures rate
    /// less. The binder refuses it on a template of any other family.
    pub fn push_with_convexity(
        &mut self,
        template: &str,
        locator: crate::products::Locator,
        price: f64,
        convexity: f64,
    ) {
        self.entries.push(SheetEntry {
            template: template.to_owned(),
            locator,
            value: price,
            convexity: Some(convexity),
        });
    }

    /// This sheet with an entry whose locator is parsed from `spelling`.
    ///
    /// # Errors
    /// [`CalibrationInstrumentBuildError`](crate::products::CalibrationInstrumentBuildError) for a spelling that
    /// is none of the locator shapes.
    pub fn with_spelled(
        self,
        template: &str,
        spelling: &str,
        value: f64,
    ) -> Result<Self, crate::products::CalibrationInstrumentBuildError> {
        let locator = crate::products::Locator::parse(spelling)?;
        Ok(self.with(template, locator, value))
    }

    /// A sheet from `(template, spelling, quote)` rows, in order, each
    /// spelling parsed as [`with_spelled`](Self::with_spelled) parses it — the
    /// Rust spelling of the nested quote dictionary Python passes.
    ///
    /// # Errors
    /// The first row whose spelling is none of the locator shapes, as
    /// [`with_spelled`](Self::with_spelled) refuses it.
    pub fn from_rows<'a>(
        rows: impl IntoIterator<Item = (&'a str, &'a str, f64)>,
    ) -> Result<Self, crate::products::CalibrationInstrumentBuildError> {
        rows.into_iter()
            .try_fold(Self::new(), |sheet, (template, spelling, quote)| {
                sheet.with_spelled(template, spelling, quote)
            })
    }

    /// The entries in sheet order.
    pub fn entries(&self) -> &[SheetEntry] {
        &self.entries
    }

    /// The templates the sheet quotes, in first-seen order.
    pub fn templates(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for e in &self.entries {
            if !out.iter().any(|t| t.eq_ignore_ascii_case(&e.template)) {
                out.push(&e.template);
            }
        }
        out
    }
}

/// Why a quote sheet could not be bound to a recipe.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RecipeQuoteError {
    /// The market carries no recipe under the key.
    NoRecipe {
        /// The key as spelled.
        key: String,
    },
    /// The sheet quotes a template the recipe does not list.
    UnlistedTemplate {
        /// The recipe's currency.
        currency: String,
        /// The template as quoted.
        template: String,
        /// The templates the recipe lists.
        listed: Vec<String>,
    },
    /// The sheet quotes an FX swap on the reverse of the pair the recipe's
    /// FX swaps are quoted on: one market, one spelling.
    MirroredFxSwap {
        /// The template as quoted.
        template: String,
        /// The FX swap template the recipe lists.
        listed: String,
        /// The listed template's outright unit, `{collateral} per {foreign}`.
        unit: String,
    },
    /// A locator shape the template cannot take.
    Shape {
        /// The template.
        template: String,
        /// Its family.
        family: &'static str,
        /// The shape quoted.
        shape: &'static str,
        /// The shapes the template takes.
        takes: &'static str,
    },
    /// A window the recipe fixes has no quote on the sheet.
    MissingWindow {
        /// The template.
        template: String,
        /// The window's start.
        start: Date,
        /// The window's end.
        end: Date,
    },
    /// A date on a policy template names no decision in the bank's schedule,
    /// or the last one, whose window the schedule does not close.
    NoDecision {
        /// The template.
        template: String,
        /// The bank.
        bank: String,
        /// The date as quoted.
        date: Date,
    },
    /// The code names no registered template.
    UnknownTemplate {
        /// The code.
        code: String,
    },
    /// The calibration instrument builder refused.
    CalibrationInstruments(crate::products::CalibrationInstrumentBuildError),
    /// A cross-currency segment's calibration instrument could not be dated or struck: the pair's
    /// spot is missing from the FX store, or the template names a currency that
    /// does not parse.
    MissingFx {
        /// The code of the template the segment's quote was for.
        curve_id: String,
    },
    /// A convexity adjustment on a quote that is not a rate future's.
    Convexity {
        /// The template.
        template: String,
        /// Its family.
        family: &'static str,
    },
    /// A convexity adjustment stated for a pillar the strip does not quote.
    ConvexityWithoutQuote {
        /// The template.
        template: String,
        /// The locator the adjustment was stated under.
        locator: String,
    },
    /// A quote overlaps an earlier segment, under a recipe that refuses
    /// overlapping segments rather than trimming them.
    Overlap {
        /// The overlapping quote's template.
        template: String,
        /// Its locator, in the sheet's spelling.
        locator: String,
        /// The date it starts accruing.
        start: Date,
        /// Its pillar.
        pillar: Date,
        /// The kept quote, from an earlier segment, whose pillar it overlaps.
        kept: String,
        /// That quote's pillar: the handover date.
        handover: Date,
    },
    /// The recipe itself is refused: a basis projection whose legs do not fit
    /// it (see
    /// [`CurveRecipe::check_basis_projections`](crate::statics::recipes::CurveRecipe::check_basis_projections)).
    Recipe {
        /// The recipe's currency.
        currency: String,
        /// The refusal, boxed so the error stays small.
        error: Box<crate::statics::recipes::RecipeError>,
    },
}

impl std::fmt::Display for RecipeQuoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecipeQuoteError::NoRecipe { key } => {
                write!(f, "the market carries no recipe for {key}")
            }
            RecipeQuoteError::UnlistedTemplate {
                currency,
                template,
                listed,
            } => write!(
                f,
                "the {currency} recipe does not build from {template}; it lists [{}]",
                listed.join(", ")
            ),
            RecipeQuoteError::MirroredFxSwap {
                template,
                listed,
                unit,
            } => write!(
                f,
                "{template} quotes the reverse of this recipe's FX swaps: quote them on \
                 {listed}, as outrights in {unit}"
            ),
            RecipeQuoteError::Shape {
                template,
                family,
                shape,
                takes,
            } => write!(
                f,
                "{template} is a {family} template and takes no {shape} locator; it takes {takes}"
            ),
            RecipeQuoteError::MissingWindow {
                template,
                start,
                end,
            } => write!(
                f,
                "the recipe fixes the window {start}..{end} on {template} and the sheet carries no quote for it"
            ),
            RecipeQuoteError::NoDecision {
                template,
                bank,
                date,
            } => write!(
                f,
                "{date} on {template} is not a decision the {bank} schedule closes a window after"
            ),
            RecipeQuoteError::UnknownTemplate { code } => {
                write!(f, "no template is registered under {code}")
            }
            RecipeQuoteError::CalibrationInstruments(e) => e.fmt(f),
            RecipeQuoteError::MissingFx { curve_id } => write!(
                f,
                "a cross-currency segment on {curve_id} needs the pair's spot in the FX store"
            ),
            RecipeQuoteError::Convexity { template, family } => write!(
                f,
                "{template} is a {family} template and takes no convexity adjustment; only a \
                 rate-future quote takes one"
            ),
            RecipeQuoteError::ConvexityWithoutQuote { template, locator } => write!(
                f,
                "{template} states a convexity adjustment at {locator} and no quote there"
            ),
            RecipeQuoteError::Overlap {
                template,
                locator,
                start,
                pillar,
                kept,
                handover,
            } => write!(
                f,
                "{template} {locator} ({start}..{pillar}) overlaps {kept}, whose pillar \
                 {handover} an earlier segment of the recipe keeps; the recipe refuses \
                 overlapping segments, so drop one of the two or let the recipe trim"
            ),
            RecipeQuoteError::Recipe { currency, error } => {
                write!(f, "the {currency} recipe is refused: {error}")
            }
        }
    }
}

impl std::error::Error for RecipeQuoteError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CalibrationInstruments(error) => Some(error),
            Self::Recipe { error, .. } => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl From<crate::products::CalibrationInstrumentBuildError> for RecipeQuoteError {
    fn from(e: crate::products::CalibrationInstrumentBuildError) -> Self {
        RecipeQuoteError::CalibrationInstruments(e)
    }
}

/// The projection `recipe` sources from tenor basis strip `template`: the
/// index code of the leg it solves. `None` where no projection names it.
fn basis_projection_of(
    recipe: &crate::statics::recipes::CurveRecipe,
    template: &str,
) -> Option<String> {
    recipe.projection_indices().find_map(|index| {
        let strip = recipe.own_strip(index)?;
        if !strip.eq_ignore_ascii_case(template) {
            return None;
        }
        recipe.basis_legs(index).map(|(solved, _)| solved)
    })
}

/// Whether `recipe` names `template` anywhere: as a discount segment, an
/// own-strip projection, or a window it fixes.
fn names(recipe: &crate::statics::recipes::CurveRecipe, template: &str) -> bool {
    use crate::statics::recipes::Projection;
    let same = |a: &str| a.eq_ignore_ascii_case(template);
    recipe.discount().iter().any(|s| same(&s.template))
        || recipe.projection_indices().any(|index| {
            matches!(recipe.projection(index), Some(Projection::OwnStrip(code)) if same(code))
        })
        || recipe.windows().iter().any(|w| same(&w.template))
}

/// Whether `date` is a 31 December — the start of the year-end turn.
fn is_year_end(date: Date) -> bool {
    date.month() == 12 && date.day() == 31
}

/// The spot date a policy window is truncated to: the par-swap template's
/// spot where the recipe has one, two business days on the meeting
/// template's calendar otherwise.
fn policy_spot(
    recipe: &crate::statics::recipes::CurveRecipe,
    meeting: &crate::statics::templates::MeetingOisTemplate,
    as_of: Date,
) -> Date {
    use crate::statics::recipes::Role;
    use crate::statics::templates::registry;
    if let Some(code) = recipe.segment(Role::ParSwaps)
        && let Some(AnyTemplate::Ois(t)) = registry::lookup(code)
    {
        return t
            .calendar
            .add_business_days(as_of, i64::from(t.spot_lag.multiplier));
    }
    meeting.calendar.add_business_days(as_of, 2)
}

/// A refusal for a locator shape `template` cannot take.
fn shape_refusal(
    template: &str,
    family: &'static str,
    locator: &crate::products::Locator,
    takes: &'static str,
) -> RecipeQuoteError {
    RecipeQuoteError::Shape {
        template: template.to_owned(),
        family,
        shape: locator.shape(),
        takes,
    }
}

/// The dates a window locator's ends stand for.
fn window_dates(
    a: &crate::products::WindowEnd,
    b: &crate::products::WindowEnd,
) -> Result<(Date, Date), RecipeQuoteError> {
    Ok((a.date()?, b.date()?))
}

/// A sheet entry on the meeting template: a window opening on a year end is
/// the turn, quoted as the simple forward over it; any other window is a
/// policy window; a decision date is the window that decision opens,
/// truncated at spot; anything else is refused by shape.
#[allow(clippy::too_many_arguments)]
fn policy_calibration_instrument(
    recipe: &crate::statics::recipes::CurveRecipe,
    t: &crate::statics::templates::MeetingOisTemplate,
    template: &AnyTemplate,
    code: &str,
    locator: &crate::products::Locator,
    value: f64,
    market: &MarketContext,
    notional: f64,
) -> Result<CalibrationInstrument, RecipeQuoteError> {
    use crate::products::{Locator, MeetingLocator};
    let as_of = market.reference_date();
    match locator {
        Locator::Window(a, b) => {
            let (start, end) = window_dates(a, b)?;
            if is_year_end(start) {
                return Ok(crate::products::turn_calibration_instrument(
                    code, template, start, end, value, notional,
                )?);
            }
            let schedule = market.try_meetings(&t.central_bank);
            Ok(crate::products::meeting_calibration_instrument(
                code,
                template,
                as_of,
                MeetingLocator::Window { start, end },
                value,
                notional,
                schedule.as_ref(),
            )?)
        }
        Locator::Date(decision) => {
            let no_decision = || RecipeQuoteError::NoDecision {
                template: code.to_owned(),
                bank: t.central_bank.to_string(),
                date: *decision,
            };
            let schedule = market
                .try_meetings(&t.central_bank)
                .ok_or_else(no_decision)?;
            let at = schedule
                .decisions()
                .iter()
                .position(|d| d == decision)
                .ok_or_else(no_decision)?;
            let next = *schedule.decisions().get(at + 1).ok_or_else(no_decision)?;
            let start = schedule
                .effective_of(*decision)
                .max(policy_spot(recipe, t, as_of));
            let end = schedule.effective_of(next);
            Ok(crate::products::meeting_calibration_instrument(
                code,
                template,
                as_of,
                MeetingLocator::Window { start, end },
                value,
                notional,
                Some(&schedule),
            )?)
        }
        other => Err(shape_refusal(
            code,
            template.family(),
            other,
            "a window or a decision date",
        )),
    }
}

/// A sheet entry on an FX-swap template: the outright at a tenor, in the
/// template's pair, against the pair's spot in the market's FX store.
fn fx_swap_sheet_calibration_instrument(
    t: &crate::statics::templates::FxSwapTemplate,
    template: &AnyTemplate,
    code: &str,
    tenor: Period,
    value: f64,
    market: &MarketContext,
    notional: f64,
) -> Result<CalibrationInstrument, RecipeQuoteError> {
    let missing = || RecipeQuoteError::MissingFx {
        curve_id: code.to_owned(),
    };
    let foreign: crate::statics::money::Currency = t.foreign_ccy.parse().map_err(|_| missing())?;
    let collateral: crate::statics::money::Currency =
        t.collateral_ccy.parse().map_err(|_| missing())?;
    let spot = market
        .fx()
        .view::<f64>()
        .rate(crate::marketdata::fx::CurrencyPair::new(
            foreign, collateral,
        ))
        .map_err(|_| missing())?;
    Ok(crate::products::fx_swap_calibration_instrument(
        code,
        template,
        market.reference_date(),
        tenor,
        crate::products::FxSwapQuote::Outright(value),
        notional,
        spot,
    )?)
}

/// Whether `recipe` lists the template `code` as a par-swap segment of its
/// discount.
fn discounts_on(recipe: &crate::statics::recipes::CurveRecipe, code: &str) -> bool {
    recipe.discount().iter().any(|s| {
        s.role == crate::statics::recipes::Role::ParSwaps && s.template.eq_ignore_ascii_case(code)
    })
}

fn par_sheet_calibration_instrument(
    recipe: &crate::statics::recipes::CurveRecipe,
    template: &AnyTemplate,
    code: &str,
    as_of: Date,
    tenor: Period,
    value: f64,
    notional: f64,
) -> Result<CalibrationInstrument, RecipeQuoteError> {
    let calibration_instrument = crate::products::par_calibration_instruments(
        (code, template),
        as_of,
        &[tenor],
        &[value],
        notional,
    )?
    .pop()
    .ok_or_else(|| RecipeQuoteError::UnknownTemplate {
        code: code.to_owned(),
    })?;
    // A term-index strip the recipe lists as its discount marks one
    // curve: the discount, and that index's projection.
    if matches!(template, AnyTemplate::Vanilla(_)) && discounts_on(recipe, code) {
        Ok(calibration_instrument.solving_discount())
    } else {
        Ok(calibration_instrument)
    }
}

fn ndf_sheet_calibration_instrument(
    t: &crate::statics::templates::ndf::NdfTemplate,
    template: &AnyTemplate,
    code: &str,
    tenor: Period,
    value: f64,
    market: &MarketContext,
    notional: f64,
) -> Result<CalibrationInstrument, RecipeQuoteError> {
    let spot = market
        .fx()
        .view::<f64>()
        .rate(crate::marketdata::fx::CurrencyPair::new(
            t.settlement_ccy,
            t.reference_ccy,
        ))
        .map_err(|_| RecipeQuoteError::MissingFx {
            curve_id: code.to_owned(),
        })?;
    crate::products::ndf_calibration_instrument(
        code,
        template,
        market.reference_date(),
        tenor,
        crate::products::FxSwapQuote::Outright(value),
        notional,
        spot,
    )
    .map_err(Into::into)
}

/// One sheet entry's calibration instrument, dispatched on the template's family and the
/// locator's shape.
fn sheet_calibration_instrument(
    recipe: &crate::statics::recipes::CurveRecipe,
    entry: &SheetEntry,
    template: &AnyTemplate,
    code: &str,
    market: &MarketContext,
    notional: f64,
) -> Result<CalibrationInstrument, RecipeQuoteError> {
    use crate::products::Locator;
    let as_of = market.reference_date();
    let family = template.family();
    let value = entry.value;
    if entry.convexity.is_some() && !matches!(template, AnyTemplate::Future(_)) {
        return Err(RecipeQuoteError::Convexity {
            template: code.to_owned(),
            family,
        });
    }
    let calibration_instrument = match (template, &entry.locator) {
        // A deposit at a tenor.
        (AnyTemplate::Deposit(_), Locator::Tenor(tenor)) => {
            crate::products::deposit_calibration_instrument(
                code, template, as_of, *tenor, value, notional,
            )?
        }
        // A par swap at a tenor; a forward window on an OIS.
        (AnyTemplate::Ois(_) | AnyTemplate::Vanilla(_), Locator::Tenor(tenor)) => {
            par_sheet_calibration_instrument(
                recipe, template, code, as_of, *tenor, value, notional,
            )?
        }
        (AnyTemplate::Ois(_), Locator::Window(a, b)) => {
            let (start, end) = window_dates(a, b)?;
            crate::products::window_calibration_instrument(
                code, template, start, end, value, notional,
            )?
        }
        (AnyTemplate::Ois(_), locator) => {
            return Err(shape_refusal(code, family, locator, "a tenor or a window"));
        }
        // A future by contract.
        (AnyTemplate::Future(t), Locator::Contract(contract)) => {
            crate::products::future_calibration_instrument(
                code,
                template,
                crate::products::FutureContract::parse(contract)?,
                value,
                entry.convexity.unwrap_or(0.0),
                notional / t.contract_notional,
            )?
        }
        (AnyTemplate::Future(_), locator) => {
            return Err(shape_refusal(code, family, locator, "a contract code"));
        }
        // A policy window, the turn, or a decision date: the meeting template.
        (AnyTemplate::MeetingOis(t), locator) => policy_calibration_instrument(
            recipe, t, template, code, locator, value, market, notional,
        )?,
        // The cross segments, at a tenor.
        (AnyTemplate::FxSwap(t), Locator::Tenor(tenor)) => fx_swap_sheet_calibration_instrument(
            t, template, code, *tenor, value, market, notional,
        )?,
        (AnyTemplate::Xccy(_), Locator::Tenor(tenor)) => xccy_recipe_calibration_instruments(
            code,
            template,
            as_of,
            *tenor,
            value,
            notional,
            market.fx(),
        )?
        .pop()
        .ok_or_else(|| RecipeQuoteError::UnknownTemplate {
            code: code.to_owned(),
        })?,
        (AnyTemplate::Ndf(t), Locator::Tenor(tenor)) => {
            ndf_sheet_calibration_instrument(t, template, code, *tenor, value, market, notional)?
        }
        // An NDS strip marks its index's projection.
        (AnyTemplate::Nds(_), Locator::Tenor(tenor)) => {
            crate::products::nds_calibration_instrument(
                code, template, as_of, *tenor, value, notional,
            )?
            .solving_projection()
        }
        // A basis strip marks the projection the recipe sources from it,
        // whichever leg carries the spread, the other leg held.
        (AnyTemplate::TenorBasis(_), Locator::Tenor(tenor)) => {
            let calibration_instrument = crate::products::tenor_basis_calibration_instrument(
                code, template, as_of, *tenor, value, notional,
            )?;
            match basis_projection_of(recipe, code) {
                Some(index) => calibration_instrument.solving_index(index),
                None => calibration_instrument,
            }
        }
        (AnyTemplate::Fra(_), Locator::Tenor(tenor)) => {
            crate::products::fra_calibration_instrument(
                code, template, as_of, *tenor, value, notional,
            )?
        }
        // Every other family takes a tenor and nothing else.
        (_, locator) => {
            return Err(shape_refusal(code, family, locator, "a tenor"));
        }
    };
    Ok(calibration_instrument)
}

/// A quote the binder left out of the curve because it overlaps an earlier
/// segment of the recipe: the quote as the sheet stated it, the dates that
/// put it in the overlap, and the kept quote whose pillar it overlaps.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DroppedQuote {
    /// The template, in its registered spelling.
    pub template: String,
    /// Where the quote sat, in the sheet's spelling.
    pub locator: crate::products::Locator,
    /// The quote in the template's own units.
    pub value: f64,
    /// A rate future's convexity adjustment, where the sheet stated one.
    pub convexity: Option<f64>,
    /// The date the quote's instrument starts accruing.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub start: Date,
    /// The quote's pillar.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub pillar: Date,
    /// The column label of the kept quote whose pillar it overlaps.
    pub overlapped_by: String,
    /// That quote's pillar: the handover date the overlap is measured from.
    #[cfg_attr(feature = "serde", serde(with = "crate::persist::dates"))]
    pub handover: Date,
}

impl std::fmt::Display for DroppedQuote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} {} dropped: {}..{} overlaps {}, pillar {}",
            self.template, self.locator, self.start, self.pillar, self.overlapped_by, self.handover
        )
    }
}

/// What a sheet binds to under a recipe: the calibration instruments that become pillars, in
/// sheet order, and the quotes left out as overlapping an earlier segment.
#[derive(Clone, Debug)]
pub struct Bound {
    /// The kept calibration instruments, in sheet order.
    pub calibration_instruments: Vec<CalibrationInstrument>,
    /// The dropped quotes, in sheet order; empty where nothing overlapped.
    pub dropped: Vec<DroppedQuote>,
}

/// The spot date the trim pass reads a quote's start against: the latest of
/// the as-of date, the policy spot where the recipe has a par-OIS or meeting
/// template, and the start of every quote the sheet states at a tenor — a
/// deposit, a par swap, an FX or cross-currency swap starts at its spot by
/// construction.
fn recipe_spot(
    recipe: &crate::statics::recipes::CurveRecipe,
    as_of: Date,
    built: &[(&SheetEntry, CalibrationInstrument)],
) -> Date {
    use crate::products::Locator;
    use crate::statics::recipes::Role;
    use crate::statics::templates::registry;
    let meeting = recipe
        .segment(Role::PolicyPath)
        .and_then(registry::lookup)
        .and_then(|t| match t {
            AnyTemplate::MeetingOis(m) => Some(m),
            _ => None,
        });
    let policy = match &meeting {
        Some(m) => Some(policy_spot(recipe, m, as_of)),
        None => match recipe.segment(Role::ParSwaps).and_then(registry::lookup) {
            Some(AnyTemplate::Ois(t)) => Some(
                t.calendar
                    .add_business_days(as_of, i64::from(t.spot_lag.multiplier)),
            ),
            _ => None,
        },
    };
    built
        .iter()
        .filter(|(entry, _)| matches!(entry.locator, Locator::Tenor(_)))
        .filter(|(_, calibration_instrument)| {
            !matches!(
                *calibration_instrument.instrument,
                crate::instruments::AnyInstrument::Fra(_)
            )
        })
        .filter_map(|(_, calibration_instrument)| calibration_instrument.accrual_start())
        .chain(policy)
        .fold(as_of, Date::max)
}

/// The trim pass: the recipe's discount segments in order, each quote of a
/// later segment kept only where it does not overlap the last pillar an
/// earlier segment kept — a quote starting after spot must start on or after
/// it, one starting at spot must mature after it. Turns and windows the
/// recipe fixes are never dropped and move nothing; a quote on no discount
/// segment (an own strip) is untouched.
fn trim(
    recipe: &crate::statics::recipes::CurveRecipe,
    as_of: Date,
    built: Vec<(&SheetEntry, CalibrationInstrument)>,
) -> Result<Bound, RecipeQuoteError> {
    use crate::products::Locator;
    use crate::statics::meetings::KnotKind;
    use crate::statics::recipes::Overlap;
    if recipe.overlap() == Overlap::Allow {
        return Ok(Bound {
            calibration_instruments: built.into_iter().map(|(_, r)| r).collect(),
            dropped: Vec::new(),
        });
    }
    let spot = recipe_spot(recipe, as_of, &built);
    let segment_of = |entry: &SheetEntry| {
        recipe
            .discount()
            .iter()
            .position(|s| s.template.eq_ignore_ascii_case(&entry.template))
    };
    let fixed = |entry: &SheetEntry| {
        recipe.windows().iter().any(|w| {
            w.template.eq_ignore_ascii_case(&entry.template)
                && matches!(&entry.locator, Locator::Window(a, b)
                    if window_dates(a, b).is_ok_and(|(s, e)| s == w.start && e == w.end))
        })
    };
    let mut keep = vec![true; built.len()];
    let mut dropped: Vec<(usize, DroppedQuote)> = Vec::new();
    // The handover: the last pillar the segments bound so far keep, and the
    // column label of the quote that sets it.
    let mut handover: Option<(Date, String)> = None;
    for segment in 0..recipe.discount().len() {
        let mut members: Vec<usize> = (0..built.len())
            .filter(|&i| segment_of(built[i].0) == Some(segment))
            .collect();
        members.sort_by_key(|&i| built[i].1.pillar);
        let mut last: Option<(Date, String)> = None;
        for i in members {
            let (entry, calibration_instrument) = &built[i];
            let exempt =
                matches!(calibration_instrument.knot, Some(KnotKind::Turn(_))) || fixed(entry);
            if exempt {
                continue;
            }
            let start = calibration_instrument.accrual_start().unwrap_or(as_of);
            let overlaps = handover.as_ref().is_some_and(|(h, _)| {
                if start <= spot {
                    calibration_instrument.pillar <= *h
                } else {
                    start < *h
                }
            });
            if let (true, Some((h, label))) = (overlaps, &handover) {
                let code = crate::statics::recipes::canonical(&entry.template);
                if recipe.overlap() == Overlap::Refuse {
                    return Err(RecipeQuoteError::Overlap {
                        template: code,
                        locator: entry.locator.to_string(),
                        start,
                        pillar: calibration_instrument.pillar,
                        kept: label.clone(),
                        handover: *h,
                    });
                }
                keep[i] = false;
                dropped.push((
                    i,
                    DroppedQuote {
                        template: code,
                        locator: entry.locator.clone(),
                        value: entry.value,
                        convexity: entry.convexity,
                        start,
                        pillar: calibration_instrument.pillar,
                        overlapped_by: label.clone(),
                        handover: *h,
                    },
                ));
                continue;
            }
            if last
                .as_ref()
                .is_none_or(|(p, _)| calibration_instrument.pillar > *p)
            {
                last = Some((
                    calibration_instrument.pillar,
                    calibration_instrument.column_label(),
                ));
            }
        }
        if let Some((p, label)) = last
            && handover.as_ref().is_none_or(|(h, _)| p > *h)
        {
            handover = Some((p, label));
        }
    }
    dropped.sort_by_key(|(i, _)| *i);
    Ok(Bound {
        calibration_instruments: built
            .into_iter()
            .zip(keep)
            .filter_map(|((_, r), k)| k.then_some(r))
            .collect(),
        dropped: dropped.into_iter().map(|(_, d)| d).collect(),
    })
}

/// The calibration instruments a sheet binds to a recipe — [`bind_sheet`]'s kept calibration instruments, with
/// the quotes it drops as overlapping an earlier segment left out.
///
/// # Errors
/// As [`bind_sheet`].
pub fn calibration_instruments_for(
    recipe: &crate::statics::recipes::CurveRecipe,
    sheet: &QuoteSheet,
    market: &MarketContext,
    notional: f64,
) -> Result<Vec<CalibrationInstrument>, RecipeQuoteError> {
    bind_sheet(recipe, sheet, market, notional).map(|b| b.calibration_instruments)
}

/// What a sheet binds to under a recipe: one calibration instrument per entry, dispatched on
/// the template's family and the locator's shape, then trimmed as the
/// recipe's [`Overlap`](crate::statics::recipes::Overlap) setting says.
///
/// A template the recipe does not name is refused by name, a shape the
/// template cannot take by shape, and a window the recipe fixes must be on
/// the sheet. The market supplies the as-of date, the FX spots a cross
/// segment reads, and the bank schedules that name a policy window's
/// decision.
///
/// Trimming takes the recipe's discount segments in order. The handover is
/// the last pillar kept from the segments before the one being bound; a
/// quote starting after spot (a meeting window, a future, a forward OIS
/// window) is kept only if it starts on or after the handover, and one
/// starting at spot (a deposit, a par swap, an FX or cross-currency swap)
/// only if it matures after it. Quotes within one segment are never measured
/// against each other; turns and windows the recipe fixes are never dropped
/// and do not move the handover. Under `trim` a dropped quote is reported in
/// [`Bound::dropped`]; under `refuse` it is an error; under `allow` every
/// quote binds.
///
/// # Errors
/// [`RecipeQuoteError`] as each variant says; [`RecipeQuoteError::Overlap`]
/// for an overlapping quote under a recipe that refuses them.
pub fn bind_sheet(
    recipe: &crate::statics::recipes::CurveRecipe,
    sheet: &QuoteSheet,
    market: &MarketContext,
    notional: f64,
) -> Result<Bound, RecipeQuoteError> {
    use crate::products::Locator;
    use crate::statics::templates::registry;
    recipe
        .check_basis_projections()
        .map_err(|error| RecipeQuoteError::Recipe {
            currency: recipe.currency().to_owned(),
            error: Box::new(error),
        })?;
    let mut calibration_instruments: Vec<(&SheetEntry, CalibrationInstrument)> =
        Vec::with_capacity(sheet.entries().len());
    for entry in sheet.entries() {
        let quoted = entry.template.as_str();
        if !names(recipe, quoted) {
            if let Some(refused) = mirrored_fx_swap(recipe, quoted) {
                return Err(refused);
            }
            return Err(RecipeQuoteError::UnlistedTemplate {
                currency: recipe.currency().to_owned(),
                template: quoted.to_owned(),
                listed: recipe.templates().iter().map(|t| (*t).to_owned()).collect(),
            });
        }
        let template =
            registry::lookup(quoted).ok_or_else(|| RecipeQuoteError::UnknownTemplate {
                code: quoted.to_owned(),
            })?;
        let code = crate::statics::recipes::canonical(quoted);
        calibration_instruments.push((
            entry,
            sheet_calibration_instrument(recipe, entry, &template, &code, market, notional)?,
        ));
    }
    // A window the recipe fixes must be on the sheet.
    for w in recipe.windows() {
        let on_sheet = sheet.entries().iter().any(|e| {
            e.template.eq_ignore_ascii_case(&w.template)
                && matches!(&e.locator, Locator::Window(a, b)
                    if window_dates(a, b).is_ok_and(|(s, en)| s == w.start && en == w.end))
        });
        if !on_sheet {
            return Err(RecipeQuoteError::MissingWindow {
                template: w.template.clone(),
                start: w.start,
                end: w.end,
            });
        }
    }
    trim(recipe, market.reference_date(), calibration_instruments)
}

/// The refusal for an FX swap quoted on the reverse of the pair the recipe's
/// own FX swap template is quoted on, naming the template to use instead.
fn mirrored_fx_swap(
    recipe: &crate::statics::recipes::CurveRecipe,
    quoted: &str,
) -> Option<RecipeQuoteError> {
    use crate::statics::templates::registry;
    let listed = recipe.fx_swaps_segment()?;
    let (AnyTemplate::FxSwap(q), AnyTemplate::FxSwap(l)) =
        (registry::lookup(quoted)?, registry::lookup(listed)?)
    else {
        return None;
    };
    (q.foreign_ccy == l.collateral_ccy && q.collateral_ccy == l.foreign_ccy).then(|| {
        RecipeQuoteError::MirroredFxSwap {
            template: crate::statics::recipes::canonical(quoted),
            listed: listed.to_owned(),
            unit: format!("{} per {}", l.collateral_ccy, l.foreign_ccy),
        }
    })
}

fn xccy_recipe_calibration_instruments(
    code: &str,
    template: &AnyTemplate,
    as_of: Date,
    tenor: Period,
    basis: f64,
    notional: f64,
    fx: &FxRates,
) -> Result<Vec<CalibrationInstrument>, RecipeQuoteError> {
    use crate::statics::templates::xccy::XccyLegSide;
    let AnyTemplate::Xccy(t) = template else {
        return Err(RecipeQuoteError::CalibrationInstruments(
            crate::products::CalibrationInstrumentBuildError::NotCrossCurrency {
                code: code.to_owned(),
                family: template.family(),
            },
        ));
    };
    let missing = || RecipeQuoteError::MissingFx {
        curve_id: code.to_owned(),
    };
    let quoted = t.leg(t.quoted_spread_leg);
    let other = match t.quoted_spread_leg {
        XccyLegSide::Leg1 => &t.leg2,
        XccyLegSide::Leg2 => &t.leg1,
    };
    let pair = crate::marketdata::fx::CurrencyPair::new(
        quoted.currency.parse().map_err(|_| missing())?,
        other.currency.parse().map_err(|_| missing())?,
    );
    let spot = fx.view::<f64>().rate(pair).map_err(|_| missing())?;
    Ok(crate::products::cross_currency_calibration_instruments(
        t,
        as_of,
        &[tenor],
        &[basis],
        notional,
        spot,
    )?)
}

/// The helpers `sheet` binds to under `market`'s effective recipe for `key`,
/// each on `notional` — [`calibration_instruments_for`] on the recipe the market resolves: the
/// kept calibration instruments, without the quotes the recipe drops as overlapping an earlier
/// segment.
///
/// # Errors
/// [`RecipeQuoteError::NoRecipe`] for a market carrying no recipe under
/// `key`; otherwise as [`calibration_instruments_for`].
pub fn recipe_calibration_instruments_at(
    market: &MarketContext,
    key: &crate::statics::collateral::CollateralSpec,
    sheet: &QuoteSheet,
    notional: f64,
) -> Result<Vec<CalibrationInstrument>, RecipeQuoteError> {
    recipe_bound_at(market, key, sheet, notional).map(|(_, bound)| bound.calibration_instruments)
}

/// What `sheet` binds to under `market`'s effective recipe for `key`, beside
/// the key whose discount it solves: `key` itself, or the peer a key derived
/// through the collateral switch is solved under.
fn recipe_bound_at(
    market: &MarketContext,
    key: &crate::statics::collateral::CollateralSpec,
    sheet: &QuoteSheet,
    notional: f64,
) -> Result<(crate::statics::collateral::CollateralSpec, Bound), RecipeQuoteError> {
    let recipe = market
        .try_recipe(key)
        .ok_or_else(|| RecipeQuoteError::NoRecipe {
            key: key.to_string(),
        })?;
    if let Some(peer) = switch_peer(key, &recipe) {
        return recipe_bound_at(market, &peer, sheet, notional);
    }
    Ok((key.clone(), bind_sheet(&recipe, sheet, market, notional)?))
}

/// The one cross key a recipe derived through its own cash-flow currency
/// reads (`Y-CSA-X` for `X-CSA-Y` via X, the collateral switch), which is
/// where a sheet marked under the derived key is solved. `None` for any other
/// recipe, a third-currency hub included: it reads two cross keys, so one
/// sheet names neither.
fn switch_peer(
    key: &crate::statics::collateral::CollateralSpec,
    recipe: &crate::statics::recipes::CurveRecipe,
) -> Option<crate::statics::collateral::CollateralSpec> {
    let via = recipe.discount_via()?;
    if key.cashflow_ccy() != Some(via) {
        return None;
    }
    let [_, _, peer] = crate::statics::recipes::triangulated_sources(key, via)?;
    Some(peer)
}

/// The market with the curves its recipe for `key` describes solved from
/// `sheet` and pinned, beside the solves — [`recipe_calibration_instruments_at`] through the
/// helper verb.
///
/// The quotes the recipe drops as overlapping an earlier segment (see
/// [`bind_sheet`]) are reported twice: on the solve of the discount curve the
/// recipe builds, as [`HelperSolve::dropped`], and on the market returned, as
/// [`MarketContext::dropped_quotes`] under that curve. They are not calibration instruments, so
/// the curve's pillars, ladder and refit cover the kept quotes alone.
///
/// # Errors
/// [`CalibrationError::Recipe`] for a market carrying no recipe under `key`
/// or a sheet the recipe cannot bind; whatever the helper verb refuses.
pub fn calibrate_recipe(
    market: &MarketContext,
    key: &crate::statics::collateral::CollateralSpec,
    sheet: &QuoteSheet,
    options: &CalibrationOptions,
) -> Result<(MarketContext, Vec<HelperSolve>), CalibrationError> {
    use crate::market::risk::CurveId;
    let (solved, bound) = recipe_bound_at(market, key, sheet, options.notional)
        .map_err(|e| CalibrationError::Recipe(Box::new(e)))?;
    let (out, mut solves) =
        calibrate_curve_helpers(market, &bound.calibration_instruments, options)?;
    let discount = CurveId::Discount(solved);
    if let Some(solve) = solves.iter_mut().find(|s| s.roles.contains(&discount)) {
        solve.dropped.clone_from(&bound.dropped);
    }
    let out = out.with_dropped_quotes(discount, bound.dropped);
    // A key derived through the switch is declared over the peer just solved.
    let switch = market
        .try_recipe(key)
        .filter(|r| switch_peer(key, r).is_some());
    let Some(recipe) = switch else {
        return Ok((out, solves));
    };
    let (Some((cashflow, collateral)), Some(via)) = (key.parts(), recipe.discount_via()) else {
        return Ok((out, solves));
    };
    let parse = |code: &str| {
        code.parse::<crate::Currency>()
            .map_err(|_| CalibrationError::Malformed("a switch key names two currencies"))
    };
    let out = out
        .with_discount_via(parse(cashflow)?, parse(via)?, parse(collateral)?)
        .map_err(|_| CalibrationError::Malformed("the switch hub is the cash-flow currency"))?;
    Ok((out, solves))
}
