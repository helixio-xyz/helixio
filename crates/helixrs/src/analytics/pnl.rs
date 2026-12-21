//! P&L attribution between two markets, in parameter space.
//!
//! Three verbs over the same move `Δ = after − before`, one lifted input at a
//! time:
//!
//! - [`market_diff`] — the move itself, under a layout guard: two markets are
//!   comparable only if their lifted input sequences are identical, and a
//!   mismatch names the first input that differs rather than attributing a
//!   hazard move to a rates pillar.
//! - [`predicted_pnl`] — first order from the risk vector at `before`, plus the
//!   quadratic term from **one** second-order valuation seeded along the whole
//!   move: `lift_directional` puts `Δ` on a `SecondOrderForward` derivative, and the second
//!   derivative that comes back is exactly `Δᵀ H Δ`. No Hessian is assembled,
//!   nothing is bumped, and the term is exact rather than a diagonal guess.
//!   The same pass along the move restricted to one axis group, and to two,
//!   splits it exactly by the groups that moved ([`GammaTerms`]): an own
//!   gamma per group and one symmetric cross gamma per pair, by the
//!   polarisation identity `d_aᵀ H d_b = ½[q(d_a + d_b) − q(d_a) − q(d_b)]`.
//!   That is `1 + m + m(m − 1)/2` passes for `m` moved groups, a handful on a
//!   daily move, and still no matrix: the split is by axis pair, which is what
//!   a reconciliation reads, not by input.
//! - [`explain_pnl`] — the sequential revaluation ladder: inputs move from
//!   `before` to `after` one axis group at a time, each step a full valuation.
//!   A step takes the axis's curves as `after` holds them — a scenario's shock
//!   transform, which carries no parameter, included — and its parameters at
//!   `after`'s values. The final step **is** `npv(after)` bit for bit, checked,
//!   and the legs close to the actual P&L within the round-off of summing them.
//!
//! Both attributions refuse a move they cannot see
//! ([`PnlError::MoveOutsideParameters`]): the prediction reads the risk vector
//! at `before`, whose coordinates a shock transform is not in, and the ladder
//! moves only what an axis holds.
//!
//! [`reconcile`] aligns the two attributions by axis and names what each
//! leg's difference is made of: the leg's own gamma, its cross gamma with the
//! axes the ladder moved before it — the step-order effect, as a number — and
//! the residual neither explains. The differences sum to the prediction's
//! quadratic-plus-residual, the own and cross columns to its second-order
//! terms.
//!
//! **What became known comes first.** A print the ending market holds and the
//! starting market does not is not a move of a parameter the starting market
//! has: it is a new parameter. The layout guard relaxes in exactly that one
//! way — a [`MarketInputId::Fixing`] present on the `after` side alone is
//! lifted out as a newly published print, and every other difference is still
//! refused — and both attributions begin by publishing those prints onto the
//! starting market: the [`ExplainLeg::Resets`] leg of the ladder, the `resets` term
//! of the prediction. [`reset_pnl`] is the same step read per print, the way a
//! desk reads it: the forecast the print replaced, the print, the move, the
//! sensitivity, the P&L. Both markets must be valued on the same day; the
//! overnight move — yesterday's close to today's — re-dates every pillar and
//! is a carry-and-roll step, not this one.
//!
//! **Across days** the ladder starts with two legs of its own
//! (`explain_across_days`): the [`ExplainLeg::Cash`] the book was paid
//! between the dates, and the [`ExplainLeg::Carry`] — the book on the
//! starting market's quotes rebuilt at the ending date, less its starting
//! value. From that rolled market to the ending one is a same-day move, which
//! the ladder above explains.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::qad::SecondOrderForward;
use jiff::civil::Date;

use crate::curves::discount::{CurveError, YieldCurve};
use crate::market::context::PricingError;
use crate::market::risk::{CurveId, MarketInputId, RiskAxis, RiskError, axis_of};
use crate::market::store::MarketContext;
use crate::marketdata::fixings::FixingStore;
use crate::statics::indices::registry;
use crate::trading::Book;

/// Where two markets' lifted input sequences first diverge.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutMismatch {
    /// The first position at which the sequences differ.
    pub index: usize,
    /// The input at that position in the starting market, if any.
    pub before: Option<MarketInputId>,
    /// The input at that position in the ending market, if any.
    pub after: Option<MarketInputId>,
}

/// An attribution that could not be produced.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PnlError {
    /// The two markets do not lift to the same input sequence, so their
    /// parameters cannot be compared position by position. Boxed: it names
    /// two inputs, and an error that size on every `Result` would tax the
    /// happy path.
    LayoutMismatch(Box<LayoutMismatch>),
    /// A valuation inside the attribution failed.
    Pricing(PricingError),
    /// The risk pass failed.
    Risk(RiskError),
    /// A directional lift was refused.
    Curve(CurveError),
    /// The ending market's value is not the starting market's structure at
    /// the ending market's parameters: the two differ by something no
    /// attribution step moves — a curve built another way, or, for the
    /// prediction, a scenario's shock transform, which carries no parameter.
    MoveOutsideParameters {
        /// What the attribution reached: the starting structure (or the
        /// ladder's last step) at the ending parameters.
        reached: f64,
        /// The ending market's own value.
        after: f64,
    },
    /// The two markets are valued on different days. A reset attribution
    /// publishes prints onto one day's market; the move from one day's close
    /// to the next re-dates every pillar and is a carry-and-roll step this
    /// module does not take.
    ValuationDateMismatch {
        /// The starting market's valuation date.
        before: Date,
        /// The ending market's valuation date.
        after: Date,
    },
}

impl fmt::Display for PnlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PnlError::LayoutMismatch(m) => write!(
                f,
                "the markets lift to different inputs at position {}: {} vs {}",
                m.index,
                m.before
                    .as_ref()
                    .map_or("nothing".to_owned(), ToString::to_string),
                m.after
                    .as_ref()
                    .map_or("nothing".to_owned(), ToString::to_string)
            ),
            PnlError::Pricing(e) => write!(f, "{e}"),
            PnlError::Risk(e) => write!(f, "{e}"),
            PnlError::Curve(e) => write!(f, "{e}"),
            PnlError::MoveOutsideParameters { reached, after } => write!(
                f,
                "the ending market values at {after} but its parameters in the starting \
                 market's structure reach {reached}: the two differ by something the \
                 attribution cannot move — a curve built another way, or a scenario shock, \
                 which carries no parameter (`explain_pnl` attributes a shock; a prediction from \
                 risk cannot see one)"
            ),
            PnlError::ValuationDateMismatch { before, after } => write!(
                f,
                "the markets are valued on different days, {before} and {after}: a reset \
                 attribution publishes prints onto one day's market, and the move from one \
                 close to the next is a carry-and-roll step it does not take"
            ),
        }
    }
}

impl std::error::Error for PnlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PnlError::Pricing(e) => Some(e),
            PnlError::Risk(e) => Some(e),
            PnlError::Curve(e) => Some(e),
            _ => None,
        }
    }
}

impl From<PricingError> for PnlError {
    fn from(e: PricingError) -> Self {
        PnlError::Pricing(e)
    }
}

impl From<RiskError> for PnlError {
    fn from(e: RiskError) -> Self {
        PnlError::Risk(e)
    }
}

impl From<CurveError> for PnlError {
    fn from(e: CurveError) -> Self {
        PnlError::Curve(e)
    }
}

/// One lifted input's move.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    /// The input that moved.
    pub input: MarketInputId,
    /// Its value in the starting market.
    pub from: f64,
    /// Its value in the ending market.
    pub to: f64,
}

impl Move {
    /// `to − from`.
    #[must_use]
    pub fn delta(&self) -> f64 {
        self.to - self.from
    }
}

/// One print the ending market holds that the starting market does not.
#[derive(Clone, Debug, PartialEq)]
pub struct Published {
    /// The index the print is filed under — the fixing store's key.
    pub index: String,
    /// The observation date.
    pub date: Date,
    /// The published rate.
    pub rate: f64,
}

/// The move between two markets, one entry per lifted input, in lift order,
/// and the prints the ending market has that the starting market lacks.
#[derive(Clone, Debug, PartialEq)]
pub struct MarketDiff {
    /// The moves, in the markets' lift order — the inputs both markets hold.
    pub moves: Vec<Move>,
    /// The prints present on the `after` side alone, in that market's lift
    /// order. Empty unless the markets share a valuation date.
    pub published: Vec<Published>,
}

impl MarketDiff {
    /// The move as a direction vector, in lift order.
    #[must_use]
    pub fn direction(&self) -> Vec<f64> {
        self.moves.iter().map(Move::delta).collect()
    }

    /// Whether no input moved.
    #[must_use]
    pub fn is_still(&self) -> bool {
        self.moves.iter().all(|m| m.delta() == 0.0)
    }
}

/// The lifted values and input identifiers of a market, passively.
fn lifted_layout(market: &MarketContext) -> Result<(Vec<f64>, Vec<MarketInputId>), PnlError> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    Ok((lifted.parameters().to_vec(), view.input_ids()))
}

/// The move from `before` to `after`, under the layout guard — with one
/// relaxation. A [`MarketInputId::Fixing`] that `after` holds and `before`
/// does not is a newly published print, not a move: it is lifted out into
/// [`MarketDiff::published`] and the remaining inputs are compared position by
/// position as ever. A print `before` holds and `after` does not is refused —
/// a print does not un-publish — and so is every other difference. Markets on
/// different valuation days get no relaxation: their prints are compared like
/// any other input.
///
/// # Errors
/// [`PnlError::LayoutMismatch`] naming the first position at which the two
/// markets' lifted inputs differ.
pub fn market_diff(before: &MarketContext, after: &MarketContext) -> Result<MarketDiff, PnlError> {
    // The moves built from the starting market as its ids are made, each
    // written once where it is kept, its ending value filled in below.
    let lifted_before = before.lift::<f64>();
    let from = lifted_before.parameters();
    let mut moves: Vec<Move> = Vec::with_capacity(from.len());
    before.view(&lifted_before)?.for_each_input_id(|input| {
        let at = moves.len();
        moves.push(Move {
            input,
            from: from[at],
            to: 0.0,
        });
    });
    let same_day = before.reference_date() == after.reference_date();
    // The usual case — the same inputs, perhaps with prints added — walked
    // without building the ending market's ids; anything else is told apart
    // below, where the first difference is named.
    let lifted = after.lift::<f64>();
    let new_prints = after
        .view(&lifted)?
        .prints_beyond(&moves, |m| &m.input, same_day);
    if let Some(new_prints) = new_prints {
        // Every ending value but the new prints', in order, is a move's.
        let all = lifted.parameters();
        let mut published = Vec::with_capacity(new_prints.len());
        let mut moved = moves.iter_mut();
        let mut kept = 0;
        for (at, index, date) in new_prints {
            // The slice first: a zip asks its first side before its second,
            // so a move is only taken when an ending value is there for it.
            for (&to, m) in all[kept..at].iter().zip(moved.by_ref()) {
                m.to = to;
            }
            published.push(Published {
                index,
                date,
                rate: all[at],
            });
            kept = at + 1;
        }
        for (m, &to) in moved.zip(&all[kept..]) {
            m.to = to;
        }
        return Ok(MarketDiff { moves, published });
    }
    listed_diff(before, after)
}

/// [`market_diff`] by building both markets' id lists and comparing them
/// position by position: what names the first difference, and what the walk
/// in `market_diff` answers without the ending market's list.
fn listed_diff(before: &MarketContext, after: &MarketContext) -> Result<MarketDiff, PnlError> {
    let (from, ids_before) = lifted_layout(before)?;
    let same_day = before.reference_date() == after.reference_date();
    let (to, ids_after) = lifted_layout(after)?;
    let (published, ids_after, to) = lift_out_new_prints(&ids_before, ids_after, to, same_day);
    let n = ids_before.len().max(ids_after.len());
    for index in 0..n {
        let b = ids_before.get(index);
        let a = ids_after.get(index);
        if b != a {
            return Err(PnlError::LayoutMismatch(Box::new(LayoutMismatch {
                index,
                before: b.cloned(),
                after: a.cloned(),
            })));
        }
    }
    Ok(MarketDiff {
        moves: moves_of(ids_before, &from, &to),
        published,
    })
}

/// Each input with its starting and ending value, in lift order — written
/// once into a list sized for them. Collected from a zip of the three owned
/// lists, each id would be copied through the stack several times on its way
/// in, which would be most of what a diff over a store of prints costs.
fn moves_of(ids: Vec<MarketInputId>, from: &[f64], to: &[f64]) -> Vec<Move> {
    let mut moves = Vec::with_capacity(ids.len().min(from.len()).min(to.len()));
    for (input, (&from, &to)) in ids.into_iter().zip(from.iter().zip(to)) {
        moves.push(Move { input, from, to });
    }
    moves
}

/// The prints in `ids_after` that `ids_before` lacks, taken out of the
/// sequence with their values, when the markets share a day.
fn lift_out_new_prints(
    ids_before: &[MarketInputId],
    ids_after: Vec<MarketInputId>,
    to: Vec<f64>,
    same_day: bool,
) -> (Vec<Published>, Vec<MarketInputId>, Vec<f64>) {
    if !same_day {
        return (Vec::new(), ids_after, to);
    }
    // The prints the start already held, as a set: asking the whole id list
    // once per print is a scan of every input for every fixing.
    let held: std::collections::HashSet<&MarketInputId> = ids_before
        .iter()
        .filter(|id| matches!(id, MarketInputId::Fixing { .. }))
        .collect();
    let mut published = Vec::new();
    let mut ids = Vec::with_capacity(ids_after.len());
    let mut values = Vec::with_capacity(to.len());
    for (id, value) in ids_after.into_iter().zip(to) {
        match &id {
            MarketInputId::Fixing { index, date } if !held.contains(&id) => {
                published.push(Published {
                    index: index.to_string(),
                    date: *date,
                    rate: value,
                });
            }
            _ => {
                ids.push(id);
                values.push(value);
            }
        }
    }
    (published, ids, values)
}

/// One print of the reset step: what the coupon applied before it, and the
/// print itself.
#[derive(Clone, Debug)]
struct ResetPrint {
    index: String,
    date: Date,
    /// What the print replaced: the starting market's own value where it
    /// held one (a restatement), else the index's forecast off the starting
    /// market's projection curve — the rate the coupon projected the day at;
    /// the curve's front, for a date before its reference.
    from: f64,
    to: f64,
}

/// Every print `after` holds that `before` does not, or holds at another
/// value, in date order then by index.
fn reset_prints(before: &MarketContext, diff: &MarketDiff) -> Result<Vec<ResetPrint>, PnlError> {
    let mut prints = Vec::with_capacity(diff.published.len());
    for p in &diff.published {
        prints.push(ResetPrint {
            index: p.index.clone(),
            date: p.date,
            from: forecast_of(before, &p.index, p.date)?,
            to: p.rate,
        });
    }
    for m in &diff.moves {
        if let MarketInputId::Fixing { index, date } = &m.input
            && m.delta() != 0.0
        {
            prints.push(ResetPrint {
                index: index.to_string(),
                date: *date,
                from: m.from,
                to: m.to,
            });
        }
    }
    prints.sort_by(|a, b| (a.date, &a.index).cmp(&(b.date, &b.index)));
    Ok(prints)
}

/// `market` with each of `prints` published at `at(print)` — a print already
/// held is restated.
///
/// Takes the market by value: a market no other copy shares has its prints
/// edited in place, where a borrowed one would be copied whole — every print
/// it holds — to add one.
fn with_prints(
    market: MarketContext,
    prints: &[ResetPrint],
    at: impl Fn(&ResetPrint) -> f64,
) -> MarketContext {
    // Added, not replacing: every other print, and every version a fetch
    // returned, stays as the market had it.
    market.with_fixings_added(&print_store(prints, at))
}

/// [`with_prints`] for a market only valued and then dropped: it reads the
/// same prints, and a history `before` shares is not copied to say so.
fn valuing_with_prints(
    market: MarketContext,
    prints: &[ResetPrint],
    at: impl Fn(&ResetPrint) -> f64,
) -> MarketContext {
    market.valuing_with_fixings(&print_store(prints, at))
}

/// `prints` at `at(print)`, as a store.
fn print_store(prints: &[ResetPrint], at: impl Fn(&ResetPrint) -> f64) -> FixingStore {
    let mut published: BTreeMap<(String, Date), f64> = BTreeMap::new();
    for print in prints {
        published.insert((print.index.clone(), print.date), at(print));
    }
    let observations: Vec<(&str, Date, f64)> = published
        .iter()
        .map(|((index, date), rate)| (index.as_str(), *date, *rate))
        .collect();
    // One value per key by construction, which is the only way the store
    // refuses a set of observations.
    FixingStore::from_observations(&observations).expect("a map holds one rate per index and date")
}

/// The reset step. A market that lacks a print the book has accrued refuses
/// to value, so the step does not start from `before` as given: it starts
/// from `before` with each new print standing at the forecast it replaced —
/// the value the book carried while the print was projected, and `before`'s
/// own value to round-off where it prices without the print — and ends at
/// `before` with every print published. `diff` is the move from there to
/// `after`, whose layouts now agree. `None` when `after` publishes nothing
/// new.
struct ResetStep {
    market: MarketContext,
    diff: MarketDiff,
    /// The book's value at the seeded start.
    npv_before: f64,
    /// The book's value with every print published.
    value: f64,
}

fn reset_step(
    book: &Book,
    before: &MarketContext,
    after: &MarketContext,
    diff: &MarketDiff,
) -> Result<Option<ResetStep>, PnlError> {
    let prints = reset_prints(before, diff)?;
    if prints.is_empty() {
        return Ok(None);
    }
    let seeded = valuing_with_prints(before.clone(), &prints, |p| p.from);
    let npv_before = value_of(book, &seeded)?;
    let market = with_prints(before.clone(), &prints, |p| p.to);
    let value = value_of(book, &market)?;
    let diff = market_diff(&market, after)?;
    Ok(Some(ResetStep {
        market,
        diff,
        npv_before,
        value,
    }))
}

/// Whether the two markets are valued on the same day.
fn same_day(before: &MarketContext, after: &MarketContext) -> Result<(), PnlError> {
    let (b, a) = (before.reference_date(), after.reference_date());
    if b == a {
        Ok(())
    } else {
        Err(PnlError::ValuationDateMismatch {
            before: b,
            after: a,
        })
    }
}

/// The rate the coupon applied to `date` while the print was projected: the
/// index's own window, simple on its day count, off `market`'s projection
/// curve for that index — not the curve's continuously compounded forward.
/// A curve reaches no date before its reference, and a print that needs
/// attributing is usually dated before it; for such a date the forecast is
/// the index's forecast **at the reference date**, the front of the curve
/// read flat backward, which is the rate the curve projects an unprinted day
/// at.
pub(crate) fn forecast_of(
    market: &MarketContext,
    index: &str,
    date: Date,
) -> Result<f64, PnlError> {
    let ix = registry::lookup(index)
        .or_else(|| registry::lookup_by_name(index))
        .ok_or(PnlError::Curve(CurveError::Malformed(
            "the print's index is not registered, so the window its forecast covers is unknown",
        )))?;
    let id = CurveId::Projection(index.to_owned());
    let (curve, _) = market
        .curve(&id)
        .or_else(|| market.curve(&CurveId::Projection(ix.name().to_owned())))
        .ok_or_else(|| PnlError::Pricing(market.missing_curve(&id)))?;
    let view = curve.view::<f64>();
    let reachable = date.max(view.reference_date());
    Ok(ix.forecast(&view as &dyn YieldCurve<f64>, reachable)?)
}

/// One published print's contribution to the reset step.
#[derive(Clone, Debug, PartialEq)]
pub struct ResetRow {
    /// The index the print is filed under.
    pub index: String,
    /// The observation date.
    pub date: Date,
    /// What the print replaced: the index's own forecast off the starting
    /// market's projection curve for the date — at the curve's reference date
    /// where the print is dated before it, the front of the curve read flat
    /// backward — or, for a restated print, the value the starting market
    /// held.
    pub forecast: f64,
    /// The print the ending market holds.
    pub print: f64,
    /// `print − forecast`, in basis points.
    pub move_bp: f64,
    /// The book's sensitivity to the print on the ending market, per basis
    /// point — the fixing row of its risk vector.
    pub risk_bp: f64,
    /// The exact revaluation from publishing this print, the prints before
    /// it in date order already published.
    pub pnl: f64,
}

/// The reset step read per print.
#[derive(Clone, Debug, PartialEq)]
pub struct ResetPnl {
    /// One row per print published or restated, in date order.
    pub rows: Vec<ResetRow>,
    /// The book's value with each print standing at the forecast it
    /// replaced: what the book carried while the prints were projected.
    pub before: f64,
    /// The book's value with every print published.
    pub after: f64,
    /// The step itself, `after − before` — what the rows' `pnl` sum to
    /// within round-off, and what the ladder's [`ExplainLeg::Resets`] leg
    /// carries, bit for bit.
    pub total: f64,
}

impl ResetPnl {
    /// The rows as a table — `index`, `date`, `forecast`, `print`, `move_bp`,
    /// `risk_bp`, `pnl` — one row per print in date order. What the Python
    /// `ResetPnl.records()` returns.
    #[must_use]
    pub fn records(&self) -> crate::market::frame::Records {
        use crate::market::frame::Column;
        let rows = &self.rows;
        crate::market::frame::Records::new(vec![
            (
                "index",
                Column::Text(rows.iter().map(|r| r.index.clone()).collect()),
            ),
            (
                "date",
                Column::Date(rows.iter().map(|r| Some(r.date)).collect()),
            ),
            (
                "forecast",
                Column::Number(rows.iter().map(|r| r.forecast).collect()),
            ),
            (
                "print",
                Column::Number(rows.iter().map(|r| r.print).collect()),
            ),
            (
                "move_bp",
                Column::Number(rows.iter().map(|r| r.move_bp).collect()),
            ),
            (
                "risk_bp",
                Column::Number(rows.iter().map(|r| r.risk_bp).collect()),
            ),
            ("pnl", Column::Number(rows.iter().map(|r| r.pnl).collect())),
        ])
    }

    /// The rows' `pnl` summed.
    #[must_use]
    pub fn explained(&self) -> f64 {
        self.rows.iter().map(|r| r.pnl).sum()
    }
}

/// The reset P&L of `book` from `start` to `end`: one row per print `end`
/// holds and `start` does not, or holds at another value, each the exact
/// revaluation from the forecast the print replaced to the print, the earlier
/// prints already published, beside the move and the sensitivity. The walk
/// starts from `start` with every new print standing at its forecast, since
/// a market lacking a print the book has accrued does not value.
///
/// # Errors
/// [`PnlError::ValuationDateMismatch`] when the markets are valued on
/// different days; the layout guard for any difference other than the
/// prints; a missing projection curve or unregistered index for a print's
/// forecast; the risk pass; a valuation.
pub fn reset_pnl(
    book: &Book,
    start: &MarketContext,
    end: &MarketContext,
) -> Result<ResetPnl, PnlError> {
    same_day(start, end)?;
    let diff = market_diff(start, end)?;
    let prints = reset_prints(start, &diff)?;
    let (_, risk) = book.risk_on(end)?;
    // Only valued: the walk's markets read the prints without a copy of the
    // history `start` shares.
    let mut market = valuing_with_prints(start.clone(), &prints, |p| p.from);
    let npv_before = value_of(book, &market)?;
    let mut current = npv_before;
    let mut rows = Vec::with_capacity(prints.len());
    for print in &prints {
        market = valuing_with_prints(market, std::slice::from_ref(print), |p| p.to);
        let next = value_of(book, &market)?;
        let id = MarketInputId::Fixing {
            index: print.index.as_str().into(),
            date: print.date,
        };
        rows.push(ResetRow {
            index: print.index.clone(),
            date: print.date,
            forecast: print.from,
            print: print.to,
            move_bp: (print.to - print.from) * 1e4,
            risk_bp: risk.get(&id).unwrap_or(0.0) * 1e-4,
            pnl: next - current,
        });
        current = next;
    }
    Ok(ResetPnl {
        rows,
        before: npv_before,
        after: current,
        total: current - npv_before,
    })
}

/// The passive value of `book` against `market`.
fn value_of(book: &Book, market: &MarketContext) -> Result<f64, PnlError> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    Ok(book.npv_with(&view)?)
}

/// The second-order term split exactly by the axis groups that moved.
///
/// With `q(v) = vᵀ H v` from one second-order pass along `v`, and `d_a` the
/// move restricted to the inputs of group `a` (an axis, or `None` for the
/// inputs on no axis), each own term is `½ q(d_a)` and each cross term is
/// `d_aᵀ H d_b = ½ [q(d_a + d_b) − q(d_a) − q(d_b)]`, the polarisation
/// identity. The terms sum to `½ q(Σ d_a)`, the one-pass quadratic, within
/// round-off, and no Hessian is assembled: `1 + m + m(m − 1)/2` directional
/// passes for `m` moved groups. A group with no moved input contributes
/// exactly zero and is left out.
#[derive(Clone, Debug, PartialEq)]
pub struct GammaTerms {
    /// `½ d_aᵀ H d_a` per moved group, in [`RiskAxis::ALL`] order with
    /// `None` last.
    pub own: Vec<(Option<RiskAxis>, f64)>,
    /// `d_aᵀ H d_b` per moved pair, the first group earlier in the same
    /// order; one symmetric number per pair.
    pub cross: Vec<(Option<RiskAxis>, Option<RiskAxis>, f64)>,
    /// The one-pass quadratic less the sum of the terms: round-off, reported
    /// as a health check rather than hidden.
    pub closure: f64,
}

impl GammaTerms {
    /// The terms summed: the quadratic less the closure.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.own.iter().map(|(_, v)| v).sum::<f64>()
            + self.cross.iter().map(|(_, _, v)| v).sum::<f64>()
    }

    /// The own term of `group`, zero where it did not move.
    #[must_use]
    pub fn own_of(&self, group: Option<RiskAxis>) -> f64 {
        self.own
            .iter()
            .find(|(g, _)| *g == group)
            .map_or(0.0, |(_, v)| *v)
    }

    /// The cross term between two groups, in either order; zero where either
    /// did not move or the two are one.
    #[must_use]
    pub fn cross_between(&self, a: Option<RiskAxis>, b: Option<RiskAxis>) -> f64 {
        self.cross
            .iter()
            .find(|(x, y, _)| (*x == a && *y == b) || (*x == b && *y == a))
            .map_or(0.0, |(_, _, v)| *v)
    }
}

/// A predicted explain: first order per input, second order along the move.
#[derive(Clone, Debug)]
pub struct PredictedPnl {
    /// `risk_i · Δ_i` per input, in lift order.
    pub rows: Vec<(MarketInputId, f64)>,
    /// `½ Δᵀ H Δ`, from one directional second-order valuation.
    pub quadratic: f64,
    /// The quadratic split by the axis groups that moved: own gamma per
    /// group, cross gamma per pair, and the closure of the split.
    pub gamma: GammaTerms,
    /// The reset step: the exact revaluation from each new print's forecast
    /// to the print, for the prints the ending market holds and the starting
    /// market does not. Zero when there are none. The first and second order
    /// are taken from the market with the prints, so `resets + first_order +
    /// quadratic + residual` is `after − before`.
    pub resets: f64,
    /// The book's value against the starting market — with each new print
    /// standing at the forecast it replaced, where there are any, since a
    /// market lacking a print the book has accrued does not value.
    pub before: f64,
    /// The book's value against the ending market.
    pub after: f64,
    /// `after − before − resets − Σ rows − quadratic`: what the reset step
    /// and the first and second order do not explain.
    pub residual: f64,
}

impl PredictedPnl {
    /// The first-order rows as a table: `input`, the market input as it is
    /// keyed, and `value`, its risk times its move.
    #[must_use]
    pub fn records(&self) -> crate::market::frame::Records {
        use crate::market::frame::{Column, Records};
        Records::new(vec![
            (
                "input",
                Column::Text(self.rows.iter().map(|(id, _)| id.to_string()).collect()),
            ),
            (
                "value",
                Column::Number(self.rows.iter().map(|(_, v)| *v).collect()),
            ),
        ])
    }

    /// The first-order total.
    #[must_use]
    pub fn first_order(&self) -> f64 {
        self.rows.iter().map(|(_, v)| v).sum()
    }

    /// The actual P&L, `after − before`.
    #[must_use]
    pub fn actual(&self) -> f64 {
        self.after - self.before
    }

    /// The quadratic's own-gamma terms, one per moved group: [`GammaTerms::own`].
    #[must_use]
    pub fn own_gamma(&self) -> &[(Option<RiskAxis>, f64)] {
        &self.gamma.own
    }

    /// The quadratic's cross-gamma terms, one per moved pair:
    /// [`GammaTerms::cross`].
    #[must_use]
    pub fn cross_gamma(&self) -> &[(Option<RiskAxis>, Option<RiskAxis>, f64)] {
        &self.gamma.cross
    }

    /// `quadratic` less the own and cross terms: [`GammaTerms::closure`].
    #[must_use]
    pub fn gamma_closure(&self) -> f64 {
        self.gamma.closure
    }

    /// The first-order rows rolled up by axis, `None` for inputs on no axis,
    /// in [`RiskAxis::ALL`] order followed by the off-axis total.
    #[must_use]
    pub fn by_axis(&self) -> Vec<(Option<RiskAxis>, f64)> {
        let mut out: Vec<(Option<RiskAxis>, f64)> =
            RiskAxis::ALL.iter().map(|a| (Some(*a), 0.0)).collect();
        out.push((None, 0.0));
        let off_axis = out.len() - 1;
        for (id, v) in &self.rows {
            let slot = axis_of(id)
                .and_then(|axis| RiskAxis::ALL.iter().position(|a| *a == axis))
                .unwrap_or(off_axis);
            out[slot].1 += v;
        }
        out
    }
}

/// The predicted explain of `book` between `start` and `end`. Prints
/// `end` holds and `start` does not are published first — the `resets`
/// term, an exact step, since the risk vector at `start` has no row for a
/// print it does not hold — and the first and second order are read from
/// the market with them.
///
/// # Errors
/// The layout guard, the risk pass, a valuation, or
/// [`PnlError::MoveOutsideParameters`] when `end` differs from `start`'s
/// structure at `end`'s parameters — a scenario's shock, say, which the
/// risk vector has no coordinate for.
pub fn predicted_pnl(
    book: &Book,
    start: &MarketContext,
    end: &MarketContext,
) -> Result<PredictedPnl, PnlError> {
    let diff = market_diff(start, end)?;
    let step = reset_step(book, start, end, &diff)?;
    let (base, diff, resets, npv_before) = match &step {
        Some(s) => (
            &s.market,
            &s.diff,
            s.value - s.npv_before,
            Some(s.npv_before),
        ),
        None => (start, &diff, 0.0, None),
    };
    let (npv_start, risk) = book.risk_on(base)?;
    let npv_before = npv_before.unwrap_or(npv_start);
    let rows: Vec<(MarketInputId, f64)> = diff
        .moves
        .iter()
        .map(|m| {
            (
                m.input.clone(),
                risk.get(&m.input).unwrap_or(0.0) * m.delta(),
            )
        })
        .collect();

    // One second-order valuation, seeded along the whole move.
    let direction = diff.direction();
    let along = base.lift_directional::<SecondOrderForward<f64>>(&direction)?;
    let view = base.view(&along)?;
    let forward_value: SecondOrderForward<f64> = book.npv_with(&view)?;
    let quadratic = 0.5 * forward_value.second_derivative();
    let gamma = gamma_terms(book, base, diff, quadratic)?;

    let npv_after = value_of(book, end)?;
    // The prediction reads `start`'s structure: where `end` differs by
    // more than its parameters, the risk vector cannot see the move.
    let reached = value_at(book, base, diff, &vec![true; diff.moves.len()])?;
    if reached.to_bits() != npv_after.to_bits() {
        return Err(PnlError::MoveOutsideParameters {
            reached,
            after: npv_after,
        });
    }
    let first_order: f64 = rows.iter().map(|(_, v)| v).sum();
    let residual = npv_after - npv_start - first_order - quadratic;
    Ok(PredictedPnl {
        rows,
        quadratic,
        gamma,
        resets,
        before: npv_before,
        after: npv_after,
        residual,
    })
}

/// The slot of an input's group: its axis's position in [`RiskAxis::ALL`],
/// or one past the end for an input on no axis.
fn group_slot(id: &MarketInputId) -> usize {
    axis_of(id)
        .and_then(|axis| RiskAxis::ALL.iter().position(|a| *a == axis))
        .unwrap_or(RiskAxis::ALL.len())
}

/// The group a slot labels: the axis, or `None` for the off-axis group.
fn group_label(slot: usize) -> Option<RiskAxis> {
    RiskAxis::ALL.get(slot).copied()
}

/// `vᵀ H v` from one second-order pass of `book` on `market` along `v`.
fn second_along(book: &Book, market: &MarketContext, direction: &[f64]) -> Result<f64, PnlError> {
    let along = market.lift_directional::<SecondOrderForward<f64>>(direction)?;
    let view = market.view(&along)?;
    let forward_value: SecondOrderForward<f64> = book.npv_with(&view)?;
    Ok(forward_value.second_derivative())
}

/// The split of `quadratic` — `½ dᵀ H d` along the whole of `diff` — by the
/// groups that moved, per [`GammaTerms`]. With one moved group the whole
/// move is that group's move, so its own term is `quadratic` itself and no
/// pass is repeated.
fn gamma_terms(
    book: &Book,
    market: &MarketContext,
    diff: &MarketDiff,
    quadratic: f64,
) -> Result<GammaTerms, PnlError> {
    let mut moved = vec![false; RiskAxis::ALL.len() + 1];
    for m in &diff.moves {
        if m.delta() != 0.0 {
            moved[group_slot(&m.input)] = true;
        }
    }
    let groups: Vec<usize> = (0..moved.len()).filter(|&g| moved[g]).collect();
    let direction_on = |a: usize, b: Option<usize>| -> Vec<f64> {
        diff.moves
            .iter()
            .map(|m| {
                let slot = group_slot(&m.input);
                if slot == a || Some(slot) == b {
                    m.delta()
                } else {
                    0.0
                }
            })
            .collect()
    };

    let mut singles = Vec::with_capacity(groups.len());
    if groups.len() == 1 {
        // `0.5 * x` and `2.0 * (0.5 * x)` are exact, so the own term is the
        // one-pass quadratic bit for bit and the closure is zero.
        singles.push(2.0 * quadratic);
    } else {
        for &g in &groups {
            singles.push(second_along(book, market, &direction_on(g, None))?);
        }
    }
    let own: Vec<(Option<RiskAxis>, f64)> = groups
        .iter()
        .zip(&singles)
        .map(|(&g, &q)| (group_label(g), 0.5 * q))
        .collect();
    let mut cross = Vec::with_capacity(groups.len() * groups.len().saturating_sub(1) / 2);
    for (i, &a) in groups.iter().enumerate() {
        for (j, &b) in groups.iter().enumerate().skip(i + 1) {
            let pair = second_along(book, market, &direction_on(a, Some(b)))?;
            cross.push((
                group_label(a),
                group_label(b),
                0.5 * (pair - singles[i] - singles[j]),
            ));
        }
    }
    let mut terms = GammaTerms {
        own,
        cross,
        closure: 0.0,
    };
    terms.closure = quadratic - terms.total();
    Ok(terms)
}

/// What a ladder step moved: the prints that became known, one axis, or
/// everything no axis holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExplainLeg {
    /// Across days, the cash the book was paid after the starting date and up
    /// to the ending one, in its reporting currency. First where present.
    Cash,
    /// Across days, time passing with the quotes held: the book on the
    /// starting market's quotes rebuilt at the ending date, less its value on
    /// the starting market. Second where present.
    Carry,
    /// The prints the ending market holds and the starting market did not,
    /// published first. Present only when there are such prints.
    Resets,
    /// One axis's curves and parameters, as the ending market holds them.
    Axis(RiskAxis),
    /// The inputs on no axis, and any axis the caller left out of the order:
    /// the last step, which lands on the ending market.
    Unexplained,
}

impl ExplainLeg {
    /// The axis this leg moved, if it is an axis leg.
    #[must_use]
    pub fn axis(self) -> Option<RiskAxis> {
        match self {
            ExplainLeg::Axis(axis) => Some(axis),
            ExplainLeg::Cash | ExplainLeg::Carry | ExplainLeg::Resets | ExplainLeg::Unexplained => {
                None
            }
        }
    }
}

impl fmt::Display for ExplainLeg {
    /// `cash`, `carry`, `resets`, the axis's canonical spelling, or nothing —
    /// the empty cell the unexplained leg shows.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExplainLeg::Cash => f.write_str("cash"),
            ExplainLeg::Carry => f.write_str("carry"),
            ExplainLeg::Resets => f.write_str("resets"),
            ExplainLeg::Axis(axis) => write!(f, "{axis}"),
            ExplainLeg::Unexplained => Ok(()),
        }
    }
}

/// A step-revaluation explain.
#[derive(Clone, Debug)]
pub struct ExplainReport {
    /// One leg per step, in the order walked: what moved, and the value
    /// change it produced. Across days [`ExplainLeg::Cash`] and
    /// [`ExplainLeg::Carry`] first, then [`ExplainLeg::Resets`] where the
    /// ending market publishes prints the starting one lacks, then the axes in
    /// order, and last [`ExplainLeg::Unexplained`], the off-axis inputs.
    pub legs: Vec<(ExplainLeg, f64)>,
    /// The axis order the ladder walked.
    pub order: Vec<RiskAxis>,
    /// The book's value against the starting market — with each new print
    /// standing at the forecast it replaced, where the resets leg is present.
    pub before: f64,
    /// The value at the final step — `after`'s parameters, so `npv(after)`.
    pub after: f64,
    /// The cash paid between the two dates; zero within one day.
    pub cash: f64,
}

impl ExplainReport {
    /// The legs as a table of `axis` and `value`: `resets` first where
    /// present, then the axes in the order walked, and last the empty-axis
    /// leg, carried as an empty label rather than dropped so the rows still
    /// sum to the move they explain. What the Python `ExplainReport.records()`
    /// returns.
    #[must_use]
    pub fn records(&self) -> crate::market::frame::Records {
        use crate::market::frame::Column;
        crate::market::frame::Records::new(vec![
            (
                "axis",
                Column::Text(self.legs.iter().map(|(leg, _)| leg.to_string()).collect()),
            ),
            (
                "value",
                Column::Number(self.legs.iter().map(|(_, v)| *v).collect()),
            ),
        ])
    }

    /// The actual P&L, `after − before + cash`.
    #[must_use]
    pub fn actual(&self) -> f64 {
        self.after - self.before + self.cash
    }

    /// The legs summed, which closes to [`actual`](Self::actual) within the
    /// round-off of the summation.
    #[must_use]
    pub fn explained(&self) -> f64 {
        self.legs.iter().map(|(_, v)| v).sum()
    }
}

/// The default ladder order: the axes as declared.
#[must_use]
pub fn default_order() -> Vec<RiskAxis> {
    RiskAxis::ALL.to_vec()
}

/// The step-revaluation explain of `book` from `start` to `end`: first
/// the prints `end` holds that `start` does not, published onto `start`
/// as the [`ExplainLeg::Resets`] leg (present only when there are any), then one
/// axis group at a time in `order`: at its step an axis takes `end`'s
/// rate, repo, security-spread, credit or inflation curves (shock transforms
/// included) and `end`'s value of every parameter on it. Axes absent from
/// `order`, and inputs on no axis, move together in the final leg, so the last
/// step is `end`.
///
/// # Errors
/// The layout guard, a valuation, or [`PnlError::MoveOutsideParameters`] when
/// the last step does not value bit for bit as `end` — the markets differ by
/// something no step moves.
pub fn explain_pnl(
    book: &Book,
    start: &MarketContext,
    end: &MarketContext,
    order: &[RiskAxis],
) -> Result<ExplainReport, PnlError> {
    let diff = market_diff(start, end)?;
    let mut legs = Vec::with_capacity(order.len() + 2);
    let (mut market, diff, npv_before, mut current) =
        if let Some(step) = reset_step(book, start, end, &diff)? {
            legs.push((ExplainLeg::Resets, step.value - step.npv_before));
            (step.market, step.diff, step.npv_before, step.value)
        } else {
            let npv_before = value_of(book, start)?;
            (start.clone(), diff, npv_before, npv_before)
        };
    let mut moved = vec![false; diff.moves.len()];
    // Each move's axis, found once: a step marks its own axis's moves rather
    // than asking every move — a store's thousands of prints included —
    // its axis again per step.
    let mut by_axis: Vec<(RiskAxis, Vec<usize>)> = Vec::new();
    for (at, m) in diff.moves.iter().enumerate() {
        if let Some(axis) = axis_of(&m.input) {
            match by_axis.iter_mut().find(|(a, _)| *a == axis) {
                Some((_, members)) => members.push(at),
                None => by_axis.push((axis, vec![at])),
            }
        }
    }

    for axis in order {
        // A step that moves nothing values as the step before it did, bit for
        // bit, so it is not valued again: its leg is zero either way.
        let mut stepped = axis_repins(&market, end, *axis);
        let members = by_axis.iter().find(|(a, _)| a == axis).map(|(_, m)| m);
        for &at in members.into_iter().flatten() {
            if !moved[at] {
                moved[at] = true;
                let m = &diff.moves[at];
                stepped |= m.to.to_bits() != m.from.to_bits();
            }
        }
        let next = if stepped {
            market = with_axis_from(market, end, *axis);
            value_at(book, &market, &diff, &moved)?
        } else {
            current
        };
        legs.push((ExplainLeg::Axis(*axis), next - current));
        current = next;
    }
    // Everything not yet moved — off-axis inputs and any axis the caller left
    // out — lands together, and the market is now `end`'s inputs.
    let mut stepped = moved
        .iter()
        .zip(&diff.moves)
        .any(|(on, m)| !*on && m.to.to_bits() != m.from.to_bits());
    for axis in RiskAxis::ALL {
        if !order.contains(&axis) && axis_repins(&market, end, axis) {
            market = with_axis_from(market, end, axis);
            stepped = true;
        }
    }
    let final_value = if stepped {
        moved.fill(true);
        value_at(book, &market, &diff, &moved)?
    } else {
        current
    };
    legs.push((ExplainLeg::Unexplained, final_value - current));

    let npv_after = value_of(book, end)?;
    if final_value.to_bits() != npv_after.to_bits() {
        return Err(PnlError::MoveOutsideParameters {
            reached: final_value,
            after: npv_after,
        });
    }
    Ok(ExplainReport {
        legs,
        order: order.to_vec(),
        before: npv_before,
        after: final_value,
        cash: 0.0,
    })
}

/// The explain of `book` across days: `cash`, what the book was paid after
/// `before`'s date and up to `after`'s, as the [`ExplainLeg::Cash`] leg; the
/// [`ExplainLeg::Carry`] leg, from `before` to `rolled` — `before`'s quotes
/// rebuilt at `after`'s date, each print the book reads in between at the
/// forecast `before` projected it at; and from `rolled` to `after`, a
/// same-day move, the ladder of [`explain_pnl`]. The legs sum to `npv(after) −
/// npv(before) + cash`.
///
/// # Errors
/// As [`explain_pnl`] from `rolled` to `after`, and a valuation on `before`.
pub(crate) fn explain_across_days(
    book: &Book,
    before: &MarketContext,
    rolled: &MarketContext,
    after: &MarketContext,
    cash: f64,
    order: &[RiskAxis],
) -> Result<ExplainReport, PnlError> {
    let npv_before = value_of(book, before)?;
    let mut report = explain_pnl(book, rolled, after, order)?;
    report.legs.splice(
        0..0,
        [
            (ExplainLeg::Cash, cash),
            (ExplainLeg::Carry, report.before - npv_before),
        ],
    );
    report.before = npv_before;
    report.cash = cash;
    Ok(report)
}

/// `market` with `axis`'s curves taken from `after`: its rate, repo and
/// security-spread curves, its credit curves or its inflation curves, each
/// as `after` holds it — a scenario's shock transform included, which is a
/// move no parameter carries. The other axes' inputs are parameters alone
/// (FX spots, vol surfaces, correlation, recovery), moved by [`value_at`].
fn with_axis_from(market: MarketContext, after: &MarketContext, axis: RiskAxis) -> MarketContext {
    let mut market = market;
    for (id, curve) in after.curves() {
        if crate::trading::axis_of_curve(&id) == axis {
            market = crate::trading::repin(market, &id, curve);
        }
    }
    match axis {
        RiskAxis::Credit => {
            for (entity, curve, recovery) in after.credit_curves() {
                market = market.with_credit_curve(entity, curve, recovery);
            }
        }
        RiskAxis::Inflation => {
            for (key, curve) in after.inflation_curves() {
                market = market.with_inflation_curve(key, curve);
            }
        }
        _ => {}
    }
    market
}

/// Whether [`with_axis_from`] would hand `market` a curve it does not already
/// hold: some curve on `axis` that `after` holds is not the very one `market`
/// does. Identity, not equality — a curve that only compares equal is still
/// re-pinned, so a step is skipped only where nothing at all would change.
fn axis_repins(market: &MarketContext, after: &MarketContext, axis: RiskAxis) -> bool {
    let held = market.curves();
    let rates = after.curves().into_iter().any(|(id, curve)| {
        crate::trading::axis_of_curve(&id) == axis
            && !matches!(id, CurveId::Credit(_) | CurveId::Inflation(_))
            && !held.iter().any(|(h, c)| *h == id && Arc::ptr_eq(c, &curve))
    });
    rates
        || match axis {
            RiskAxis::Credit => {
                let held = market.credit_curves();
                after
                    .credit_curves()
                    .into_iter()
                    .any(|(entity, curve, recovery)| {
                        !held.iter().any(|(e, c, r)| {
                            *e == entity
                                && Arc::ptr_eq(c, &curve)
                                && r.map(f64::to_bits) == recovery.map(f64::to_bits)
                        })
                    })
            }
            RiskAxis::Inflation => {
                let held = market.inflation_curves();
                after.inflation_curves().into_iter().any(|(key, curve)| {
                    !held
                        .iter()
                        .any(|(k, c)| *k == key && Arc::ptr_eq(c, &curve))
                })
            }
            _ => false,
        }
}

/// The book's value against `market` with every input `moved` at `diff`'s
/// ending value and the rest at its starting value.
///
/// # Errors
/// [`PnlError::LayoutMismatch`] if re-pinning changed `market`'s layout, and
/// a valuation's own error.
fn value_at(
    book: &Book,
    market: &MarketContext,
    diff: &MarketDiff,
    moved: &[bool],
) -> Result<f64, PnlError> {
    let mut lifted = market.lift::<f64>();
    if let Some(index) = market
        .view(&lifted)?
        .first_input_mismatch(diff.moves.iter().map(|m| &m.input))
    {
        // The failure path alone names the inputs.
        let view_ids = market.view(&lifted)?.input_ids();
        return Err(PnlError::LayoutMismatch(Box::new(LayoutMismatch {
            index,
            before: diff.moves.get(index).map(|m| m.input.clone()),
            after: view_ids.get(index).cloned(),
        })));
    }
    for ((slot, m), on) in lifted
        .parameters_mut()
        .iter_mut()
        .zip(&diff.moves)
        .zip(moved)
    {
        *slot = if *on { m.to } else { m.from };
    }
    let view = market.view(&lifted)?;
    Ok(book.npv_with(&view)?)
}

/// One leg of a reconciliation, its terms named.
#[derive(Clone, Debug, PartialEq)]
pub struct ReconciliationRow {
    /// The leg: the resets, an axis, or the off-axis remainder.
    pub leg: ExplainLeg,
    /// The first-order term from risk on the axis — the prediction. For the
    /// resets leg, the prediction's own reset step, which is the same exact
    /// revaluation, so that row's difference is zero.
    pub predicted: f64,
    /// The ladder's leg on the axis — the revaluation.
    pub explained: f64,
    /// `explained − predicted`: what the leg holds beyond its first order,
    /// made of the three terms below.
    pub difference: f64,
    /// The own gamma of the groups this leg moves: their own terms, and the
    /// cross terms among them where the leg moves several together.
    pub own_gamma: f64,
    /// The cross gamma between this leg's groups and every group an earlier
    /// leg moved — the ladder's step-order effect, as a number.
    pub cross_gamma: f64,
    /// `difference − own_gamma − cross_gamma`: what neither the first nor the
    /// second order explains on this leg.
    pub residual: f64,
}

/// The two attributions aligned by axis.
#[derive(Clone, Debug)]
pub struct Reconciliation {
    /// One row per ladder leg, in the ladder's order.
    pub rows: Vec<ReconciliationRow>,
}

impl Reconciliation {
    /// The rows as a table: `axis`, `predicted`, `explained`, `difference`,
    /// `own_gamma`, `cross_gamma` and `residual`, one row per ladder leg.
    #[must_use]
    pub fn records(&self) -> crate::market::frame::Records {
        use crate::market::frame::{Column, Records};
        let number = |read: fn(&ReconciliationRow) -> f64| {
            Column::Number(self.rows.iter().map(read).collect())
        };
        Records::new(vec![
            (
                "axis",
                Column::Text(self.rows.iter().map(|r| r.leg.to_string()).collect()),
            ),
            ("predicted", number(|r| r.predicted)),
            ("explained", number(|r| r.explained)),
            ("difference", number(|r| r.difference)),
            ("own_gamma", number(|r| r.own_gamma)),
            ("cross_gamma", number(|r| r.cross_gamma)),
            ("residual", number(|r| r.residual)),
        ])
    }

    /// The differences summed: the ladder's total over the prediction's
    /// first-order total, which is the prediction's quadratic plus residual
    /// within summation round-off.
    #[must_use]
    pub fn total_difference(&self) -> f64 {
        self.rows.iter().map(|row| row.difference).sum()
    }

    /// The residuals summed: the prediction's closure plus residual within
    /// summation round-off, since the own and cross columns sum to its
    /// second-order terms.
    #[must_use]
    pub fn total_residual(&self) -> f64 {
        self.rows.iter().map(|row| row.residual).sum()
    }
}

/// The groups a ladder leg moves: none for the resets, one axis for an axis
/// leg, and for the final leg every axis the ladder did not take plus the
/// inputs on no axis.
fn leg_groups(leg: ExplainLeg, order: &[RiskAxis]) -> Vec<Option<RiskAxis>> {
    match leg {
        ExplainLeg::Cash | ExplainLeg::Carry | ExplainLeg::Resets => Vec::new(),
        ExplainLeg::Axis(axis) => vec![Some(axis)],
        ExplainLeg::Unexplained => RiskAxis::ALL
            .iter()
            .filter(|axis| !order.contains(axis))
            .map(|axis| Some(*axis))
            .chain(std::iter::once(None))
            .collect(),
    }
}

/// Aligns a predicted explain with a ladder explain over the same move, and
/// decomposes each leg's difference. A leg moves a set of groups — one axis,
/// or for the final leg every axis the ladder did not take plus the inputs on
/// no axis; its own gamma is those groups' own terms and the cross terms among
/// them, its cross gamma the cross terms between them and every group an
/// earlier leg moved, and its residual the rest. Each second-order term lands
/// on exactly one leg, so the columns sum to the prediction's terms.
#[must_use]
pub fn reconcile(predicted: &PredictedPnl, explained: &ExplainReport) -> Reconciliation {
    let first_by_axis = predicted.by_axis();
    let gamma = &predicted.gamma;
    let mut earlier: Vec<Option<RiskAxis>> = Vec::new();
    let mut rows = Vec::with_capacity(explained.legs.len());
    for (leg, value) in &explained.legs {
        let first_order = match leg {
            ExplainLeg::Resets => predicted.resets,
            // A prediction is taken within one day; these legs are exact
            // revaluations, so a row for one differs by nothing.
            ExplainLeg::Cash | ExplainLeg::Carry => *value,
            ExplainLeg::Axis(_) | ExplainLeg::Unexplained => first_by_axis
                .iter()
                .find(|(a, _)| *a == leg.axis())
                .map_or(0.0, |(_, v)| *v),
        };
        let groups = leg_groups(*leg, &explained.order);
        let own_gamma = groups.iter().map(|g| gamma.own_of(*g)).sum::<f64>()
            + groups
                .iter()
                .enumerate()
                .flat_map(|(i, a)| groups[i + 1..].iter().map(move |b| (*a, *b)))
                .map(|(a, b)| gamma.cross_between(a, b))
                .sum::<f64>();
        let cross_gamma = groups
            .iter()
            .flat_map(|g| earlier.iter().map(move |e| (*g, *e)))
            .map(|(g, e)| gamma.cross_between(g, e))
            .sum::<f64>();
        let difference = value - first_order;
        earlier.extend(groups);
        rows.push(ReconciliationRow {
            leg: *leg,
            predicted: first_order,
            explained: *value,
            difference,
            own_gamma,
            cross_gamma,
            residual: difference - own_gamma - cross_gamma,
        });
    }
    Reconciliation { rows }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::discount::PiecewiseDiscount;
    use crate::curves::family::Curve;
    use crate::market::context::CollateralSpec;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).expect("a date")
    }

    fn curve(asof: Date, df: f64) -> Arc<Curve> {
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                asof,
                &[(d(2027, 10, 1), df), (d(2031, 10, 1), 0.82)],
            )
            .expect("a curve"),
        ))
    }

    fn market(asof: Date, rate: f64, prints: &[(&str, u32)]) -> MarketContext {
        let obs: Vec<(&str, Date, f64)> = prints
            .iter()
            .map(|(index, day)| (*index, d(2026, 9, *day), rate + f64::from(*day) * 1e-5))
            .collect();
        let curve = curve(asof, 0.96 - rate);
        MarketContext::new(asof)
            .with_discount(
                CollateralSpec::Currency("USD".parse().expect("a currency")),
                curve.clone(),
            )
            .with_projection("USD-SOFR", curve)
            .with_fixings(FixingStore::from_observations(&obs).expect("well formed"))
    }

    /// The walk answers what comparing the two id lists answers — the same
    /// diff or the same error — for every pair among: prints added before,
    /// between and after the held ones, on two indices; prints dropped; a
    /// different day; a different set of curves.
    #[test]
    fn the_walk_is_the_listed_comparison() {
        let stores: [&[(&str, u32)]; 7] = [
            &[],
            &[("USD-SOFR", 10)],
            &[("USD-SOFR", 10), ("USD-SOFR", 12)],
            &[
                ("USD-SOFR", 9),
                ("USD-SOFR", 10),
                ("USD-SOFR", 11),
                ("USD-SOFR", 12),
            ],
            &[("EUR-ESTR", 11), ("USD-SOFR", 10), ("USD-SOFR", 12)],
            &[("EUR-ESTR", 11), ("USD-SOFR", 12), ("USD-SOFR", 13)],
            &[("USD-SOFR", 12)],
        ];
        let on = d(2026, 10, 1);
        let mut markets: Vec<MarketContext> = stores
            .iter()
            .zip([0.030, 0.031, 0.032, 0.033, 0.034, 0.035, 0.036])
            .map(|(prints, rate)| market(on, rate, prints))
            .collect();
        markets.push(market(d(2026, 10, 2), 0.03, stores[2]));
        markets.push(market(on, 0.03, stores[2]).with_projection("USD-SOFR-1M", curve(on, 0.95)));
        let mut published = 0;
        for before in &markets {
            for after in &markets {
                let walked = market_diff(before, after);
                let listed = listed_diff(before, after);
                assert_eq!(format!("{walked:?}"), format!("{listed:?}"));
                published += walked.map_or(0, |diff| diff.published.len());
            }
        }
        assert!(published > 0, "some pairs publish prints");
    }
}
