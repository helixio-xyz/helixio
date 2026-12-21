//! The risk frame: a risk vector paired with the market that explains it.
//!
//! A risk pass produces `∂V/∂p` per lifted parameter. That vector alone cannot
//! answer what a desk asks, for two reasons, and the frame supplies both.
//!
//! **A parameter is not a quote.** A discount pillar holds a log discount
//! factor; a unit move in the *zero rate* it is quoted at sends that parameter
//! by `−τ`. So the frame carries the market, which knows each curve's family and
//! therefore each parameter's `∂p/∂q`.
//!
//! **A quote is not an instrument.** A desk hedges in swaps, not in pillars.
//! Flipping the vector through the calibration Jacobian each curve was pinned
//! with turns a pillar ladder into an instrument ladder — one entry per calibration instrument of
//! the ladder that built the curve. That is the [`Basis::Par`] reading, and it
//! is the reason a curve's provenance is stored beside it.
//!
//! Both readings are reductions over the *same* pass. Asking for six of them
//! costs one valuation, because the vector is produced once and each reading is
//! arithmetic over it.

use std::collections::BTreeMap;

use jiff::civil::Date;

use super::risk::{CurveId, MarketInputId, QuantityKind, RiskAxis, RiskError, RiskVector, on_axis};
use super::store::MarketContext;
use crate::calibration::CurveProvenance;
use crate::core::vocabulary::{impl_code_vocabulary, impl_vocabulary};
use crate::curves::discount::YieldCurve;
use crate::curves::family::{Curve, ParameterLabel};
use crate::curves::survival::Survival;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::time::period::{Period, PeriodUnit};

/// The quote a sensitivity is expressed against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[non_exhaustive]
pub enum Basis {
    /// The **curve node's** own quote — a continuously compounded zero rate for
    /// a discount or projection curve, a hazard for a credit curve, and the
    /// parameter itself where it already is its quote.
    ///
    /// This is the basis a risk pass produces directly, up to the per-family
    /// `∂p/∂q` weight, and it needs nothing of the market beyond the curve
    /// families themselves.
    #[default]
    Zero,
    /// The **calibrating instrument's** quote — the zero-basis gradient flipped
    /// through `∂z/∂q` into one entry per calibration instrument of the ladder that built each
    /// curve.
    ///
    /// Reportable only where every contributing curve was pinned with its
    /// ladder. A curve without one fails loud rather than dropping out of a
    /// ladder that would then silently describe part of the book.
    Par,
}

impl_vocabulary! {
    Basis, "basis";
    Zero => "zero";
    Par  => "par";
}

/// How a basis's contributions are collapsed into reported rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[non_exhaustive]
pub enum Aggregation {
    /// One row: the axis's whole exposure.
    #[default]
    Total,
    /// One row per tenor bucket. Contributions carrying no date belong to no
    /// bucket, so the buckets sum to the total exactly when every contribution
    /// on the axis is dated — which the rate, credit and inflation axes are.
    Bucketed,
    /// One row per curve, so a discount exposure is separable from a projection
    /// one.
    ByCurve,
    /// No collapsing: one row per contribution, labelled where it came from.
    ///
    /// What that row *is* follows from the basis. At [`Basis::Zero`] it is a
    /// curve pillar; at [`Basis::Par`] it is a calibration instrument of the ladder that
    /// calibrated the curve — the instrument ladder a desk hedges from.
    Ladder,
}

impl_vocabulary! {
    Aggregation, "aggregation";
    Total    => "total";
    Bucketed => "bucketed";
    ByCurve  => "by_curve";
    Ladder   => "ladder";
}

/// The unit a reading is reported in: the per-unit-quote derivative, multiplied
/// by a factor.
///
/// A risk pass produces `∂V/∂q` per **unit** of the quote. A desk reads it per
/// basis point, per vol point, per recovery point — which is the same number
/// times a constant, and a constant the caller should name rather than apply.
/// Linear, so a par ladder read at any scale still sums to its par total read at
/// that scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Scale {
    /// Per unit of the quote: the derivative as the pass produced it.
    #[default]
    Unit,
    /// Per basis point: `× 1e-4`.
    Bp,
    /// Per point of a quote read in percent — a recovery or a correlation
    /// point: `× 1e-2`.
    Percent,
    /// Per vol point of a lognormal vol: `× 1e-2`.
    VolPoint,
    /// Per any other stated multiple of the quote.
    Custom(Factor),
}

/// A custom scale's multiplier, held as its bit pattern so a [`Scale`] compares
/// and hashes exactly — which a measure used as a row key must.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Factor(u64);

impl Factor {
    /// The factor `value`, or `None` for zero or a non-finite value: neither
    /// is a unit anything can be reported in.
    #[must_use]
    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && value != 0.0).then(|| Factor(value.to_bits()))
    }

    /// The multiplier.
    #[must_use]
    pub fn value(self) -> f64 {
        f64::from_bits(self.0)
    }
}

impl Scale {
    /// The multiplier a per-unit reading is taken by.
    #[must_use]
    pub fn factor(self) -> f64 {
        match self {
            Scale::Unit => 1.0,
            Scale::Bp => 1e-4,
            Scale::Percent | Scale::VolPoint => 1e-2,
            Scale::Custom(f) => f.value(),
        }
    }

    /// A custom scale of `value`, or `None` where [`Factor::new`] refuses it.
    #[must_use]
    pub fn custom(value: f64) -> Option<Self> {
        Factor::new(value).map(Scale::Custom)
    }

    /// `x<factor>`, the open tail of the vocabulary.
    fn parse_custom(s: &str) -> Option<Self> {
        let t = s.trim();
        let digits = t.strip_prefix('x').or_else(|| t.strip_prefix('X'))?;
        digits.parse::<f64>().ok().and_then(Scale::custom)
    }
}

impl_code_vocabulary! {
    normalized; Scale, "scale", form = "x<factor>, a custom multiplier such as x1e6";
    Unit     => "unit", ["natural"];
    Bp       => "bp", ["bps"];
    Percent  => "pct", ["percent"];
    VolPoint => "volpt", ["vol_point"];
    @fallback Scale::parse_custom;
}

impl Scale {
    /// The canonical spelling: a listed name, or `x` and the shortest decimal
    /// that parses back to the factor's bits. What `Display` writes.
    #[must_use]
    pub fn code(&self) -> String {
        match self {
            Scale::Unit => "unit".to_owned(),
            Scale::Bp => "bp".to_owned(),
            Scale::Percent => "pct".to_owned(),
            Scale::VolPoint => "volpt".to_owned(),
            Scale::Custom(factor) => format!("x{}", factor.value()),
        }
    }
}

/// A caller's default scale per [`QuantityKind`] — what a book reports an
/// unscaled measure in.
///
/// A value, not a setting: a book carries one, and two books with different
/// scales report side by side in one process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Scales {
    by_kind: [Option<Scale>; QuantityKind::ALL.len()],
}

impl Scales {
    /// No defaults: every kind falls through to the measure's own.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// These defaults, with `kind` reported in `scale`.
    #[must_use]
    pub fn with(mut self, kind: QuantityKind, scale: Scale) -> Self {
        self.by_kind[Self::slot(kind)] = Some(scale);
        self
    }

    /// The default for `kind`, if one was stated.
    #[must_use]
    pub fn get(&self, kind: QuantityKind) -> Option<Scale> {
        self.by_kind[Self::slot(kind)]
    }

    fn slot(kind: QuantityKind) -> usize {
        QuantityKind::ALL
            .iter()
            .position(|k| *k == kind)
            .expect("every kind is in ALL")
    }
}

/// The tenor ladder a [`Aggregation::Bucketed`] reading falls back to where
/// the curves at risk were quoted at no tenor at all — a flat curve, a ladder
/// of dated calibration instruments: a label and the year fraction it runs to, the last one
/// open-ended.
///
/// Where the market was quoted at tenors, the reading reports on those
/// instead (see [`RiskFrame::read`]); [`RiskFrame::read_buckets`] reads on
/// the caller's own.
const BUCKETS: [(&str, f64); 6] = [
    ("1y", 1.0),
    ("2y", 2.0),
    ("5y", 5.0),
    ("10y", 10.0),
    ("30y", 30.0),
    ("30y+", f64::INFINITY),
];

/// A calibration instrument's tenor as a label carries it: ordered by its spelling's parts, so a
/// label stays totally ordered where a [`Period`] is only semantically so
/// (`12M` and `1Y` compare equal).
#[derive(Clone, Copy, Debug)]
pub struct Tenor(pub Period);

impl Tenor {
    fn key(self) -> (u8, i32) {
        let unit = match self.0.unit {
            PeriodUnit::Day => 0,
            PeriodUnit::Week => 1,
            PeriodUnit::Month => 2,
            PeriodUnit::Year => 3,
            PeriodUnit::Term => 4,
        };
        (unit, self.0.multiplier)
    }
}

impl PartialEq for Tenor {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Tenor {}

impl PartialOrd for Tenor {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Tenor {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl std::fmt::Display for Tenor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What distinguishes one row of a reading from another.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Label {
    /// The reading is one number: [`Aggregation::Total`].
    Whole,
    /// A curve, for [`Aggregation::ByCurve`].
    Curve(CurveId),
    /// A bucket of the fixed fallback ladder, for [`Aggregation::Bucketed`] on
    /// curves quoted at no tenor.
    Bucket(&'static str),
    /// A bucket at a tenor the market was quoted at, for
    /// [`Aggregation::Bucketed`]: the `5Y` of the quote sheet.
    Quoted(Tenor),
    /// A bucket on the caller's edges, for [`RiskFrame::read_buckets`]: the
    /// tenor it runs to, or past the last edge, from it on (`10Y+`).
    UpTo {
        /// The edge.
        tenor: Tenor,
        /// Whether this is the open-ended bucket past it.
        beyond: bool,
    },
    /// Inputs belonging to no curve, for [`Aggregation::ByCurve`] on an axis
    /// that carries them — an FX spot, a vol node. Grouping them under a made-up
    /// curve would name a curve that does not exist.
    Uncurved,
    /// One contribution belonging to no curve or carrying no date, for
    /// [`Aggregation::Ladder`]: a vol node, a recovery, a correlation point, an
    /// FX spot, a parametric curve's level. Labelled by the input itself,
    /// because a `Point` label of a curve alone, or of nothing, would leave
    /// every such row of the ladder reading the same.
    Input(MarketInputId),
    /// One contribution, for [`Aggregation::Ladder`]: a curve pillar at the
    /// zero basis, a calibrating instrument at the par basis.
    Point {
        /// The curve — a display label taken from the key the contribution was
        /// reached under, never a column's identity. Absent for an input
        /// belonging to no curve.
        curve: Option<CurveId>,
        /// The pillar's date, or the calibration instrument's maturity. Absent for an undated
        /// input.
        date: Option<Date>,
        /// The tenor the calibration instrument was quoted at, where the ladder carried one —
        /// the `5Y` a quote sheet says, beside the date it rolled to.
        tenor: Option<Tenor>,
        /// The calibration instrument's label where it was quoted at no tenor — a futures
        /// contract, a meeting window — read where a tenor would be.
        label: Option<String>,
    },
}

impl Label {
    /// The curve this row was reached under, where it was reached under one:
    /// a by-curve row's curve, a point's curve, an input's curve. A total, a
    /// bucket and an uncurved group carry none.
    #[must_use]
    pub fn curve(&self) -> Option<&CurveId> {
        match self {
            Label::Curve(c) => Some(c),
            Label::Point { curve, .. } => curve.as_ref(),
            Label::Input(id) => id.curve(),
            Label::Whole
            | Label::Bucket(_)
            | Label::Quoted(_)
            | Label::UpTo { .. }
            | Label::Uncurved => None,
        }
    }

    /// The pillar date this row sits at — a point's date, or a dated input's.
    #[must_use]
    pub fn date(&self) -> Option<Date> {
        match self {
            Label::Point { date, .. } => *date,
            Label::Input(id) => id.date(),
            Label::Whole
            | Label::Curve(_)
            | Label::Bucket(_)
            | Label::Quoted(_)
            | Label::UpTo { .. }
            | Label::Uncurved => None,
        }
    }
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Label::Whole => Ok(()),
            Label::Curve(c) => write!(f, "{c}"),
            Label::Bucket(b) => f.write_str(b),
            Label::UpTo { tenor, beyond } => write!(f, "{tenor}{}", if *beyond { "+" } else { "" }),
            Label::Uncurved => f.write_str("(no curve)"),
            Label::Input(id) => write!(f, "{id}"),
            // A calibration instrument quoted at a tenor reads by that tenor alone — the `5Y` a
            // quote sheet and a hedge ticket say. The curve and the date it
            // rolled to are the row's `curve` and `date` columns, not the label.
            Label::Quoted(tenor)
            | Label::Point {
                tenor: Some(tenor), ..
            } => write!(f, "{tenor}"),
            Label::Point {
                label: Some(label), ..
            } => f.write_str(label),
            Label::Point { curve, date, .. } => match (curve, date) {
                (Some(c), Some(d)) => write!(f, "{c}@{d}"),
                (Some(c), None) => write!(f, "{c}"),
                (None, Some(d)) => write!(f, "@{d}"),
                (None, None) => Ok(()),
            },
        }
    }
}

/// One labelled contribution, before it is collapsed.
#[derive(Clone, Debug)]
struct Contribution {
    curve: Option<CurveId>,
    /// The calibration instrument's label where it was quoted at no tenor.
    label: Option<String>,
    /// The calibration instrument's tenor, for a par contribution whose ladder carried one.
    tenor: Option<Tenor>,
    /// The input, kept only where it has no curve or no date: it is then
    /// the label.
    input: Option<MarketInputId>,
    date: Option<Date>,
    value: f64,
}

/// A risk pass that owns what it read: the vector, the value and the market.
///
/// [`RiskFrame`] borrows all three, which suits a reading taken where they
/// live. A pass handed on — returned from a function, kept beside a report,
/// crossed to another language — owns them, and lends a [`RiskFrame`] for
/// each reading through [`frame`](Self::frame).
#[derive(Clone, Debug)]
pub struct OwnedRiskFrame {
    risk: RiskVector,
    npv: f64,
    market: MarketContext,
}

impl OwnedRiskFrame {
    /// A frame from its parts.
    #[must_use]
    pub fn new(risk: RiskVector, npv: f64, market: MarketContext) -> Self {
        OwnedRiskFrame { risk, npv, market }
    }

    /// The frame every reading is taken from, borrowed from this one.
    #[must_use]
    pub fn frame(&self) -> RiskFrame<'_> {
        RiskFrame::new(&self.risk, self.npv, &self.market)
    }

    /// The value the pass produced.
    #[must_use]
    pub fn npv(&self) -> f64 {
        self.npv
    }

    /// The vector as collected — per parameter, unweighted and unflipped.
    #[must_use]
    pub fn risk(&self) -> &RiskVector {
        &self.risk
    }

    /// The market the pass was taken against.
    #[must_use]
    pub fn market(&self) -> &MarketContext {
        &self.market
    }

    /// The vector, the value and the market, given up.
    #[must_use]
    pub fn into_parts(self) -> (RiskVector, f64, MarketContext) {
        (self.risk, self.npv, self.market)
    }
}

/// A risk vector, the value it came from, and the market that explains both.
///
/// Holds the market by reference, so a frame built per lens-filtered sub-book
/// borrows one set of ladders rather than copying a matrix per book.
#[derive(Clone, Copy, Debug)]
pub struct RiskFrame<'a> {
    risk: &'a RiskVector,
    npv: f64,
    market: &'a MarketContext,
}

impl<'a> RiskFrame<'a> {
    /// A frame from its parts, so a risk vector collected outside a book
    /// valuation is measured through the same path as one collected inside.
    #[must_use]
    pub fn new(risk: &'a RiskVector, npv: f64, market: &'a MarketContext) -> Self {
        RiskFrame { risk, npv, market }
    }

    /// Read a book's financing positions in USD on the frame's valuation market.
    ///
    /// # Errors
    /// Fails if a required mark, valuation date or USD conversion is missing.
    pub fn financing_risk(
        &self,
        positions: &crate::trading::FinancingRisk,
        opening: Option<&MarketContext>,
    ) -> Result<Records, crate::market::context::PricingError> {
        positions.on(self.market, opening)
    }

    // Keep pillar dates, but weight parametric curves by their parallel level.
    pub(crate) fn parallel_nodes(&self, axis: RiskAxis) -> impl Iterator<Item = (Label, f64)> {
        self.zero_contributions(axis, true, false)
            .into_iter()
            .map(|c| {
                let label = match (c.curve, c.input) {
                    (Some(curve), _) => Label::Point {
                        curve: Some(curve),
                        date: c.date,
                        tenor: None,
                        label: None,
                    },
                    (_, Some(input)) => Label::Input(input),
                    _ => Label::Uncurved,
                };
                (label, c.value)
            })
    }

    /// The value the pass produced.
    #[must_use]
    pub fn npv(&self) -> f64 {
        self.npv
    }

    /// The vector as collected — per parameter, unweighted and unflipped.
    #[must_use]
    pub fn risk(&self) -> &'a RiskVector {
        self.risk
    }

    /// The date tenor buckets are measured from: the reference date the
    /// market's curves share.
    #[must_use]
    pub fn valuation_date(&self) -> Option<Date> {
        self.market
            .curves()
            .first()
            .map(|(_, curve)| curve.view::<f64>().reference_date())
    }

    /// One reading of the frame: an axis, a basis, an aggregation, and the
    /// scale the rows are reported in.
    ///
    /// The scale is applied here and nowhere else, so a report and a frame read
    /// at the same scale are the same numbers.
    ///
    /// A [`Aggregation::Bucketed`] reading reports on the market's own input
    /// buckets: one row per tenor the curves at risk were quoted at, in tenor
    /// order, a zero row where the book has no risk. A contribution on a
    /// pillar quoted at a tenor lands in that tenor's bucket; a dated one
    /// quoted at none — a futures contract, a meeting window — lands in the
    /// nearest. Only where none of those curves was quoted at a tenor does the
    /// reading fall back to the fixed `1y`, `2y`, `5y`, `10y`, `30y`, `30y+`
    /// ladder, each bucket running up to its edge.
    ///
    /// # Errors
    /// [`RiskError`] when a [`Basis::Par`] reading meets a curve pinned without
    /// its ladder, or when a [`Aggregation::Bucketed`] reading has no valuation
    /// date to measure tenors from.
    pub fn read(
        &self,
        axis: RiskAxis,
        basis: Basis,
        aggregation: Aggregation,
        scale: Scale,
    ) -> Result<Vec<(Label, f64)>, RiskError> {
        let factor = scale.factor();
        let mut rows = self.read_unit(axis, basis, aggregation)?;
        for (_, value) in &mut rows {
            *value *= factor;
        }
        Ok(rows)
    }

    /// [`read`](Self::read) per unit quote.
    fn read_unit(
        &self,
        axis: RiskAxis,
        basis: Basis,
        aggregation: Aggregation,
    ) -> Result<Vec<(Label, f64)>, RiskError> {
        let contributions = match basis {
            Basis::Zero => self.zero_contributions(
                axis,
                aggregation != Aggregation::Ladder,
                aggregation == Aggregation::Bucketed,
            ),
            Basis::Par => self.par_contributions(axis)?,
        };
        match aggregation {
            Aggregation::Total => Ok(vec![(
                Label::Whole,
                contributions.iter().map(|c| c.value).sum(),
            )]),
            Aggregation::ByCurve => {
                let mut by: BTreeMap<Option<CurveId>, f64> = BTreeMap::new();
                for c in contributions {
                    *by.entry(c.curve).or_default() += c.value;
                }
                Ok(by
                    .into_iter()
                    .map(|(k, v)| (k.map_or(Label::Uncurved, Label::Curve), v))
                    .collect())
            }
            Aggregation::Ladder => {
                let mut rows: Vec<(Label, f64)> = contributions
                    .into_iter()
                    .map(|c| {
                        let label = match (c.curve, c.input) {
                            (_, Some(input)) => Label::Input(input),
                            (curve, None) => Label::Point {
                                curve,
                                date: c.date,
                                tenor: c.tenor,
                                label: c.label,
                            },
                        };
                        (label, c.value)
                    })
                    .collect();
                rows.sort_by(|a, b| a.0.cmp(&b.0));
                Ok(rows)
            }
            Aggregation::Bucketed => {
                let quoted = self.quoted_tenors(&contributions);
                if quoted.is_empty() {
                    let edges = BUCKETS.map(|(_, edge)| edge);
                    return Ok(self
                        .bucket(contributions, &edges)?
                        .into_iter()
                        .map(|(i, v)| (Label::Bucket(BUCKETS[i].0), v))
                        .collect());
                }
                self.bucket_quoted(contributions, &quoted)
            }
        }
    }

    /// The market's input buckets for a reading: every tenor the curves
    /// `contributions` name were quoted at, with its length in years, shortest
    /// first. Two spellings of one length (`12M`, `1Y`) are one bucket, under
    /// the spelling met first.
    fn quoted_tenors(&self, contributions: &[Contribution]) -> Vec<(Tenor, f64)> {
        let mut curves: Vec<&CurveId> = contributions
            .iter()
            .filter_map(|c| c.curve.as_ref())
            .collect();
        curves.sort();
        curves.dedup();
        let on_ladders = curves
            .into_iter()
            .filter_map(|curve| self.market.provenance(curve))
            .flat_map(|ladder| ladder.entries().iter().filter_map(|entry| entry.tenor));
        let own = contributions.iter().filter_map(|c| c.tenor.map(|t| t.0));
        let mut quoted: Vec<(Tenor, f64)> = Vec::new();
        for period in on_ladders.chain(own) {
            let Some(years) = tenor_years(period) else {
                continue;
            };
            if !quoted.iter().any(|(_, held)| same_length(*held, years)) {
                quoted.push((Tenor(period), years));
            }
        }
        quoted.sort_by(|a, b| a.1.total_cmp(&b.1));
        quoted
    }

    /// `contributions` summed onto `quoted`, the market's input buckets: by
    /// the tenor its pillar was quoted at where it carries one, by the nearest
    /// bucket to its date otherwise. One row per bucket, risk or none.
    fn bucket_quoted(
        &self,
        contributions: Vec<Contribution>,
        quoted: &[(Tenor, f64)],
    ) -> Result<Vec<(Label, f64)>, RiskError> {
        let from = self.valuation_date().ok_or(RiskError::NoValuationDate)?;
        let mut sums = vec![0.0; quoted.len()];
        for c in contributions {
            let own = c.tenor.and_then(|t| tenor_years(t.0)).and_then(|years| {
                quoted
                    .iter()
                    .position(|(_, held)| same_length(*held, years))
            });
            let at = match (own, c.date) {
                (Some(at), _) => at,
                // A contribution with no date belongs to no bucket, as on the
                // fixed ladder.
                (None, None) => continue,
                (None, Some(date)) => {
                    let years = years_between(from, date);
                    (0..quoted.len())
                        .min_by(|a, b| {
                            (quoted[*a].1 - years)
                                .abs()
                                .total_cmp(&(quoted[*b].1 - years).abs())
                        })
                        .expect("a quoted ladder has a bucket")
                }
            };
            sums[at] += c.value;
        }
        Ok(quoted
            .iter()
            .zip(sums)
            .map(|((tenor, _), value)| (Label::Quoted(*tenor), value))
            .collect())
    }

    /// A zero or par reading on `axis` bucketed on `edges` rather than the
    /// fixed ladder: a bucket up to each edge, measured in years from the
    /// valuation date as the fixed ladder is, then one past the last.
    ///
    /// # Errors
    /// [`RiskError::BucketEdges`] for no edges, or edges that are not day,
    /// week, month or year tenors, positive and rising; otherwise as
    /// [`read`](Self::read).
    pub fn read_buckets(
        &self,
        axis: RiskAxis,
        basis: Basis,
        edges: &[Period],
        scale: Scale,
    ) -> Result<Vec<(Label, f64)>, RiskError> {
        if edges.is_empty() {
            return Err(RiskError::BucketEdges { edge: None });
        }
        let mut years = Vec::with_capacity(edges.len() + 1);
        for &edge in edges {
            let Some(y) = tenor_years(edge) else {
                return Err(RiskError::BucketEdges { edge: Some(edge) });
            };
            if y <= years.last().copied().unwrap_or(0.0) {
                return Err(RiskError::BucketEdges { edge: Some(edge) });
            }
            years.push(y);
        }
        years.push(f64::INFINITY);
        let contributions = match basis {
            Basis::Zero => self.zero_contributions(axis, true, false),
            Basis::Par => self.par_contributions(axis)?,
        };
        let factor = scale.factor();
        Ok(self
            .bucket(contributions, &years)?
            .into_iter()
            .map(|(i, v)| {
                let label = Label::UpTo {
                    tenor: Tenor(edges[i.min(edges.len() - 1)]),
                    beyond: i == edges.len(),
                };
                (label, v * factor)
            })
            .collect())
    }

    /// `contributions` summed by the first of `edges`, in years from the
    /// valuation date, each one's date falls on or before; the last edge is
    /// open-ended.
    fn bucket(
        &self,
        contributions: Vec<Contribution>,
        edges: &[f64],
    ) -> Result<BTreeMap<usize, f64>, RiskError> {
        let from = self.valuation_date().ok_or(RiskError::NoValuationDate)?;
        let mut by: BTreeMap<usize, f64> = BTreeMap::new();
        for c in contributions {
            // A contribution with no date belongs to no bucket rather
            // than to the first or the last, either of which would put
            // a spot or a level somewhere it is not.
            let Some(date) = c.date else { continue };
            *by.entry(bucket_of(from, date, edges)).or_default() += c.value;
        }
        Ok(by)
    }

    /// The axis's entries, each weighted into its own curve node's quote.
    ///
    /// `parallel` reads each entry as its share of the axis moving as a whole,
    /// for a sum: a fitted curve's shape parameters and a SABR node's ρ and ν
    /// then weigh nothing, where a ladder shows each as its own row.
    ///
    /// `quoted` carries, on each entry, the tenor its pillar was quoted at
    /// where its curve's ladder holds one — what a bucketed reading groups by.
    /// A ladder reading leaves it off: a zero pillar is labelled by its curve
    /// and date, not by the calibration instrument that solved it.
    fn zero_contributions(
        &self,
        axis: RiskAxis,
        parallel: bool,
        quoted: bool,
    ) -> Vec<Contribution> {
        // Each curve is weighed the first time an on-axis entry names it, so a
        // market's other curves cost the readout nothing.
        let mut weights: BTreeMap<&CurveId, Option<CurveWeights>> = BTreeMap::new();
        self.risk
            .entries()
            .iter()
            .filter(|entry| on_axis(&entry.id, axis))
            .map(|entry| {
                let curve = entry.id.curve().and_then(|id| {
                    weights
                        .entry(id)
                        .or_insert_with(|| quote_weights(self.market, id, parallel))
                        .as_ref()
                });
                Contribution {
                    curve: entry.id.curve().cloned(),
                    // An input with no curve, or none of the dates a curve's
                    // pillars carry, is told apart by nothing but itself.
                    input: (entry.id.curve().is_none() || entry.id.date().is_none())
                        .then(|| entry.id.clone()),
                    tenor: if quoted {
                        self.market
                            .ladder_row(&entry.id)
                            .ok()
                            .and_then(|(ladder, row)| ladder.entries().get(row)?.tenor)
                            .map(Tenor)
                    } else {
                        None
                    },
                    label: None,
                    date: entry.id.date(),
                    value: if parallel && is_smile_shape(&entry.id) {
                        0.0
                    } else {
                        entry.value * weight_of(&entry.id, curve)
                    },
                }
            })
            .collect()
    }

    /// The axis's entries flipped onto the instruments that calibrated them.
    ///
    /// `∂V/∂q = Σ_p (∂V/∂p)·(∂p/∂q)` where `p` runs over the pillars of the
    /// ladder a calibration instrument belongs to — which is the Jacobian's column, read down.
    /// The contraction takes the **raw** parameter sensitivity, not the
    /// zero-basis one: `∂z/∂q` is already expressed against the parameters the
    /// curve stores, so weighting first would apply `∂p/∂q` twice.
    ///
    /// Columns are keyed by the ladder's identity and position, not by the role
    /// the curve was pinned under. A curve serving two roles shares one ladder,
    /// so both roles' pillars land on the same column and sum there — which is
    /// the right answer for an instrument that calibrated a curve doing two
    /// jobs, and is not reachable if columns are keyed by role. A column is
    /// labelled by the first role the market pins its ladder under, for the
    /// same reason.
    ///
    /// A curve solved against others carries, beside its own row, a block per
    /// upstream ladder: its pillar's exposure lands on those quotes too, in
    /// the same columns the upstream's own pillars land on. A dependency on a
    /// curve that carried no ladder, or whose ladder this market does not
    /// hold, refuses the reading by name rather than dropping the block.
    ///
    /// On the vol axis the same flip runs through a SABR fit: a node's
    /// sensitivity lands on the grid quotes its slice was fitted to, through
    /// the fit's quote Jacobian. A grid node already is a quote and stands as
    /// itself.
    fn par_contributions(&self, axis: RiskAxis) -> Result<Vec<Contribution>, RiskError> {
        // Each ladder's columns, dense in column order, keyed by the ladder's
        // identity: a landing walks every column of its ladder, so one list
        // per ladder holds what a map keyed by `(identity, column)` would, in
        // the same order.
        let mut columns: BTreeMap<usize, Vec<Contribution>> = BTreeMap::new();
        let mut quotes: BTreeMap<MarketInputId, f64> = BTreeMap::new();
        for entry in self.risk.entries() {
            // An entry off the axis still reaches a rate reading through its
            // curve's dependencies: every curve a solve is handed is a rate
            // curve, so a dependency's columns are rate columns whatever axis
            // the dependent pillar sits on, and they belong to no other axis.
            let on = on_axis(&entry.id, axis);
            if on {
                match &entry.id {
                    MarketInputId::SabrNode { .. } => {
                        for (quote, weight) in self.market.sabr_par_row(&entry.id)? {
                            *quotes.entry(quote).or_default() += entry.value * weight;
                        }
                        continue;
                    }
                    MarketInputId::RateVolNode { .. }
                    | MarketInputId::CapVolNode { .. }
                    | MarketInputId::BondYieldVolNode { .. } => {
                        *quotes.entry(entry.id.clone()).or_default() += entry.value;
                        continue;
                    }
                    _ => {}
                }
            } else if axis != RiskAxis::Rate {
                continue;
            }
            // Off the axis, an entry without a ladder has no dependencies to
            // report and is not this reading's to refuse.
            let (ladder, row) = match self.market.ladder_row(&entry.id) {
                Ok(found) => found,
                Err(refusal) if on => return Err(refusal),
                Err(_) => continue,
            };
            let curve = entry.id.curve().cloned().expect("a pillar names its curve");
            let mut land = |onto: &std::sync::Arc<CurveProvenance>, weights: &[f64]| {
                let role = self.market.role_of_ladder(onto).ok_or_else(|| {
                    RiskError::UpstreamNotPinned {
                        curve: curve.clone(),
                    }
                })?;
                let identity = std::sync::Arc::as_ptr(onto) as usize;
                let held = columns.entry(identity).or_default();
                for (column, weight) in weights.iter().enumerate() {
                    // Built only for a column met the first time: the role
                    // and the label are copied once per column, not once
                    // per entry reaching it.
                    if column == held.len() {
                        held.push(Contribution {
                            curve: Some(role.clone()),
                            input: None,
                            date: Some(onto.entries()[column].maturity),
                            tenor: onto.entries()[column].tenor.map(Tenor),
                            label: onto.entries()[column].label.clone(),
                            value: 0.0,
                        });
                    }
                    held[column].value += entry.value * weight;
                }
                Ok::<(), RiskError>(())
            };
            if on {
                land(ladder, &ladder.jacobian()[row])?;
            }
            if axis != RiskAxis::Rate {
                continue;
            }
            for dependency in ladder.dependencies() {
                let Some(onto) = dependency.ladder() else {
                    return Err(RiskError::UpstreamWithoutLadder {
                        curve: curve.clone(),
                        upstream: dependency.upstream().to_owned(),
                    });
                };
                land(onto, &dependency.block()[row])?;
            }
        }
        let quoted = quotes.into_iter().map(|(input, value)| Contribution {
            curve: None,
            label: None,
            tenor: None,
            date: input.date(),
            input: Some(input),
            value,
        });
        Ok(columns.into_values().flatten().chain(quoted).collect())
    }
}

/// One column of a record set: a name, and values of one type down the column.
///
/// The shape a dataframe wants — parallel columns rather than a row per record
/// — because that is what crosses the language boundary without a per-row
/// object, and what a caller pivots from.
#[derive(Clone, Debug, PartialEq)]
pub enum Column {
    /// Text: a label, a curve name, an input's spelling.
    Text(Vec<String>),
    /// Numbers.
    Number(Vec<f64>),
    /// Dates, absent where the row has none.
    Date(Vec<Option<Date>>),
}

impl Column {
    /// This column with `other`'s cells appended, where the two are of one
    /// kind; `other` is dropped otherwise, as tables of one schema never
    /// differ in a column's kind.
    pub(crate) fn extend(&mut self, other: Column) {
        match (self, other) {
            (Column::Text(a), Column::Text(b)) => a.extend(b),
            (Column::Number(a), Column::Number(b)) => a.extend(b),
            (Column::Date(a), Column::Date(b)) => a.extend(b),
            _ => {}
        }
    }

    /// The kind of value this column holds.
    #[must_use]
    pub fn kind(&self) -> ColumnKind {
        match self {
            Column::Text(_) => ColumnKind::Text,
            Column::Number(_) => ColumnKind::Number,
            Column::Date(_) => ColumnKind::Date,
        }
    }
}

/// The kind of value a record set's column holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColumnKind {
    /// Text: a label, a curve name, an input's spelling.
    Text,
    /// Numbers.
    Number,
    /// Dates, absent where the row has none.
    Date,
}

impl_vocabulary! {
    ColumnKind, "column kind";
    Text   => "text", ["str", "string"];
    Number => "number", ["float"];
    Date   => "date";
}

impl Column {
    /// How many rows the column holds.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Column::Text(v) => v.len(),
            Column::Number(v) => v.len(),
            Column::Date(v) => v.len(),
        }
    }

    /// Whether the column holds no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// This column's cells at the rows `keep` admits, in order.
    fn rows_where(&self, keep: &impl Fn(usize) -> bool) -> Column {
        fn kept<T: Clone>(cells: &[T], keep: &impl Fn(usize) -> bool) -> Vec<T> {
            cells
                .iter()
                .enumerate()
                .filter(|(row, _)| keep(*row))
                .map(|(_, cell)| cell.clone())
                .collect()
        }
        match self {
            Column::Text(v) => Column::Text(kept(v, keep)),
            Column::Number(v) => Column::Number(kept(v, keep)),
            Column::Date(v) => Column::Date(kept(v, keep)),
        }
    }
}

/// A column-oriented record set: stable names, parallel columns of equal length.
///
/// The conversion into a dataframe or a CSV deliberately does **not** live here.
/// It lives in the Python package behind a function-local import, so no crate in
/// this workspace depends on a dataframe library and the Python dependency stays
/// genuinely optional. The **text** rendering does live here, as `Display`, so a
/// Rust caller and a Python `print` show one table.
///
/// The readings are the Python table's: [`columns`](Self::columns) in producer
/// order, [`column`](Self::column) by name, `records["name"]` panicking with the
/// held names for one it does not hold, [`len`](Self::len) as the **row** count,
/// and the typed readings on each [`Column`].
#[derive(Clone, Debug, PartialEq)]
pub struct Records(Vec<(&'static str, Column)>);

impl Records {
    /// A table from its named columns, in producer order.
    #[must_use]
    pub fn new(columns: Vec<(&'static str, Column)>) -> Self {
        Self(columns)
    }

    /// The column names, in producer order.
    pub fn columns(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.iter().map(|(name, _)| *name)
    }

    /// The column under `name`, or `None` for a name the table does not hold.
    #[must_use]
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.0.iter().find(|(n, _)| *n == name).map(|(_, c)| c)
    }

    /// How many rows the table holds — the length of every column.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.first().map_or(0, |(_, column)| column.len())
    }

    /// Whether the table holds no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The `(name, column)` pairs, in producer order.
    pub fn iter(&self) -> std::slice::Iter<'_, (&'static str, Column)> {
        self.0.iter()
    }

    /// This table restricted to the rows `keep` admits, every column kept and
    /// the rows in their order: a report read down to one measure's rows, a
    /// cashflow table down to one leg's. `keep` is asked each row's position.
    #[must_use]
    pub fn rows_where(&self, keep: impl Fn(usize) -> bool) -> Records {
        Records(
            self.0
                .iter()
                .map(|(name, column)| (*name, column.rows_where(&keep)))
                .collect(),
        )
    }
}

impl From<Vec<(&'static str, Column)>> for Records {
    fn from(columns: Vec<(&'static str, Column)>) -> Self {
        Self(columns)
    }
}

impl<'a> IntoIterator for &'a Records {
    type Item = &'a (&'static str, Column);
    type IntoIter = std::slice::Iter<'a, (&'static str, Column)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl IntoIterator for Records {
    type Item = (&'static str, Column);
    type IntoIter = std::vec::IntoIter<(&'static str, Column)>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl std::ops::Index<&str> for Records {
    type Output = Column;

    /// The column under `name`.
    ///
    /// # Panics
    /// For a name the table does not hold, naming the held columns — the
    /// Python table's `KeyError`.
    fn index(&self, name: &str) -> &Column {
        self.column(name).unwrap_or_else(|| {
            let held: Vec<&str> = self.columns().collect();
            panic!("no column {name:?}; held: {}", held.join(", "))
        })
    }
}

impl Column {
    /// The text column's values, or `None` for a column of another kind.
    #[must_use]
    pub fn text(&self) -> Option<&[String]> {
        match self {
            Column::Text(v) => Some(v),
            _ => None,
        }
    }

    /// The numeric column's values, or `None` for a column of another kind.
    #[must_use]
    pub fn numbers(&self) -> Option<&[f64]> {
        match self {
            Column::Number(v) => Some(v),
            _ => None,
        }
    }

    /// The date column's values, or `None` for a column of another kind.
    #[must_use]
    pub fn dates(&self) -> Option<&[Option<Date>]> {
        match self {
            Column::Date(v) => Some(v),
            _ => None,
        }
    }

    /// Every cell as text, and whether the column sits right: text and dates
    /// left, numbers right with thousands separators at two decimals where the
    /// column's largest finite magnitude is at least a thousand and six
    /// otherwise, so money reads as money and a rate keeps its digits. The
    /// cells `Display` prints, exposed so another rendering shows the same
    /// figures.
    #[must_use]
    pub fn render_cells(&self) -> (Vec<String>, bool) {
        match self {
            Column::Text(v) => (v.clone(), false),
            Column::Number(v) => {
                let decimals = decimals_for(v);
                (
                    v.iter().map(|x| group_thousands(*x, decimals)).collect(),
                    true,
                )
            }
            Column::Date(v) => (
                v.iter()
                    .map(|d| d.map_or_else(String::new, |d| d.strftime("%Y-%m-%d").to_string()))
                    .collect(),
                false,
            ),
        }
    }
}

/// A number with thousands separators at `decimals` places: `-51606.31` at
/// two is `-51,606.31`. `nan` and the infinities print as themselves. A value
/// that rounds to zero prints without a sign, so a `-0.00` never appears.
fn group_thousands(x: f64, decimals: usize) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let magnitude = format!("{:.*}", decimals, x.abs());
    let (int, frac) = magnitude
        .split_once('.')
        .map_or((magnitude.as_str(), None), |(i, f)| (i, Some(f)));
    let mut out = String::with_capacity(magnitude.len() + magnitude.len() / 3 + 1);
    let rounds_to_zero = magnitude.bytes().all(|b| b == b'0' || b == b'.');
    if x < 0.0 && !rounds_to_zero {
        out.push('-');
    }
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(frac) = frac {
        out.push('.');
        out.push_str(frac);
    }
    out
}

/// The decimals a numeric column prints: two when its largest finite
/// magnitude is at least a thousand, six otherwise.
fn decimals_for(values: &[f64]) -> usize {
    let largest = values
        .iter()
        .filter(|v| v.is_finite())
        .fold(0.0_f64, |m, v| m.max(v.abs()));
    if largest >= 1_000.0 { 2 } else { 6 }
}

impl std::fmt::Display for Records {
    /// The table as text: a header line, a rule of `─` with `┼` at each join,
    /// and one line per row with cells separated by `│`, each padded by a
    /// space. What `print(records)` shows in Python.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let columns: Vec<(String, Vec<String>, bool)> = self
            .iter()
            .map(|(name, column)| {
                let (cells, right) = column.render_cells();
                ((*name).to_string(), cells, right)
            })
            .collect();
        let widths: Vec<usize> = columns
            .iter()
            .map(|(name, cells, _)| {
                cells
                    .iter()
                    .map(|c| c.chars().count())
                    .max()
                    .unwrap_or(0)
                    .max(name.chars().count())
            })
            .collect();
        let pad = |text: &str, width: usize, right: bool| {
            let fill = width - text.chars().count();
            if right {
                format!(" {}{text} ", " ".repeat(fill))
            } else {
                format!(" {text}{} ", " ".repeat(fill))
            }
        };
        let header: Vec<String> = columns
            .iter()
            .zip(&widths)
            .map(|((name, _, right), w)| pad(name, *w, *right))
            .collect();
        f.write_str(&header.join("│"))?;
        f.write_str("\n")?;
        let rule: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        f.write_str(&rule.join("┼"))?;
        let rows = columns.first().map_or(0, |(_, cells, _)| cells.len());
        for row in 0..rows {
            f.write_str("\n")?;
            let line: Vec<String> = columns
                .iter()
                .zip(&widths)
                .map(|((_, cells, right), w)| pad(&cells[row], *w, *right))
                .collect();
            f.write_str(&line.join("│"))?;
        }
        Ok(())
    }
}

/// One reading's rows as records: the label, the curve and date it carries
/// where it carries them, and the number.
#[must_use]
pub fn reading_records(rows: &[(Label, f64)]) -> Records {
    Records::new(vec![
        (
            "label",
            Column::Text(rows.iter().map(|(l, _)| l.to_string()).collect()),
        ),
        (
            "curve",
            Column::Text(
                rows.iter()
                    .map(|(l, _)| l.curve().map_or_default(ToString::to_string))
                    .collect(),
            ),
        ),
        (
            "date",
            Column::Date(rows.iter().map(|(l, _)| l.date()).collect()),
        ),
        (
            "value",
            Column::Number(rows.iter().map(|(_, v)| *v).collect()),
        ),
    ])
}

/// A tenor's length in years, as a bucket edge measures it: months over
/// twelve, days over 365. `None` for a term, which has no length.
fn tenor_years(tenor: Period) -> Option<f64> {
    match (tenor.in_months(), tenor.in_days()) {
        (Some(months), _) => Some(f64::from(months) / 12.0),
        (_, Some(days)) => Some(f64::from(days) / 365.0),
        _ => None,
    }
}

/// Whether two tenor lengths are one bucket: `12M` and `1Y` are.
fn same_length(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// The years from `from` to `date`, on the 365-day year bucket edges use.
fn years_between(from: Date, date: Date) -> f64 {
    let days = (date - from).get_days();
    f64::from(days) / 365.0
}

/// Which bucket `date` falls in, measured in years from `from`.
fn bucket_of(from: Date, date: Date, edges: &[f64]) -> usize {
    let years = years_between(from, date);
    edges
        .iter()
        .position(|edge| years <= *edge)
        .unwrap_or(edges.len() - 1)
}

/// `∂p/∂q` for every free parameter a curve owns, in the order the lift reads
/// them — the walk [`Family::parameter_labels`] makes, weighted per leaf.
///
/// The space a family stores is the family's own business and not its role in
/// the market: a repo curve is often a piecewise discount curve, whose
/// parameters are log discount factors, and of the three credit families two
/// store hazards while `PiecewiseSurvival` stores `ln S`. The matches below
/// are exhaustive, so a family added to either closed set stops compiling here
/// until its space is stated.
///
/// `parallel` asks for the move a unit *parallel* zero-rate shift makes: on a
/// Nelson-Siegel or Svensson curve that is the level `β0` alone, the zero rate
/// being `β0` plus terms that vanish under a parallel move.
fn curve_weights(curve: &Curve, parallel: bool) -> Vec<f64> {
    curve
        .parameter_owners()
        .iter()
        .flat_map(|leaf| match leaf {
            Curve::NelsonSiegel(c) if parallel => level_only(c.parameters().len()),
            Curve::Svensson(c) if parallel => level_only(c.parameters().len()),
            _ => own_curve_weights(leaf),
        })
        .collect()
}

/// A unit weight on the first parameter, the level, and none on the rest.
fn level_only(parameters: usize) -> Vec<f64> {
    (0..parameters)
        .map(|i| if i == 0 { 1.0 } else { 0.0 })
        .collect()
}

/// A SABR node's ρ or ν: the smile's shape, not a level of vol.
fn is_smile_shape(id: &MarketInputId) -> bool {
    matches!(
        id,
        MarketInputId::SabrNode { parameter, .. }
            if *parameter != crate::marketdata::sabr::SabrParameter::AtmVol
    )
}

/// The move a unit quote move makes in each parameter one curve leaf owns.
fn own_curve_weights(leaf: &Curve) -> Vec<f64> {
    let logs = |dates: &[Date]| {
        let reference = leaf.view::<f64>().reference_date();
        dates
            .iter()
            .map(|date| -DayCountFraction::Act365Fixed.year_fraction(reference, *date))
            .collect()
    };
    match leaf {
        // Log discount factors: a unit zero-rate move sends `τ` years by `−τ`.
        Curve::Piecewise(c) => logs(c.pillar_dates()),
        Curve::Step(c) => logs(c.pillar_dates()),
        // Already their own quotes.
        Curve::PiecewiseSpread(c) => vec![1.0; c.pillar_dates().len()],
        Curve::RepoSpread(c) => vec![1.0; c.pillar_dates().len()],
        // A parallel rate bump moves both forwards, not the convergence speed.
        Curve::UltimateForward(_) => vec![1.0, 1.0, 0.0],
        Curve::FxImplied(c) => vec![1.0; c.parameters().len()],
        // A fitted shape has no *quotes*: nobody quotes a Nelson-Siegel β, and
        // the curve is a smoother rather than a repricer, so there is no
        // instrument whose quote moving by one basis point defines the move.
        // The identity weight is therefore the honest one — a unit move in a
        // coefficient is a unit move in that coefficient — and it makes a
        // quote-space delta on this family the parameter-space delta, which is
        // what it actually is.
        Curve::NelsonSiegel(c) => vec![1.0; c.parameters().len()],
        Curve::Svensson(c) => vec![1.0; c.parameters().len()],
        Curve::ExponentialSplines(c) => vec![1.0; c.parameters().len()],
        Curve::CubicBSplines(c) => vec![1.0; c.parameters().len()],
        // Owning no free parameters at all.
        Curve::Flat(_) | Curve::FlatSpread(_) | Curve::Shocked(_) | Curve::Rebased(_) => Vec::new(),
    }
}

/// The same, for the survival set.
fn survival_weights(curve: &Survival) -> Vec<f64> {
    curve
        .parameter_owners()
        .iter()
        .flat_map(|leaf| match leaf {
            // `ln S` at each pillar: a unit hazard move sends it by `−τ`.
            Survival::Piecewise(c) => {
                use crate::curves::survival::SurvivalProbability;
                let reference = leaf.view::<f64>().reference_date();
                c.pillar_dates()
                    .iter()
                    .map(|date| -DayCountFraction::Act365Fixed.year_fraction(reference, *date))
                    .collect()
            }
            // Hazards, which a hazard move moves one for one.
            Survival::FlatHazard(_) => vec![1.0],
            Survival::Isda(c) => vec![1.0; c.parameters().len()],
            // A density node under a unit hazard move: f′ = (h + δ)·S·e^{−δτ}
            // moves by S − τ·f at the node.
            Survival::Density(c) => {
                use crate::curves::survival::SurvivalProbability;
                let view = c.view::<f64>();
                c.parameter_dates()
                    .iter()
                    .zip(c.parameter_taus())
                    .zip(c.parameters())
                    .map(|((date, tau), f)| {
                        view.survival_probability(*date).unwrap_or(1.0) - tau * f
                    })
                    .collect()
            }
            Survival::Shocked(_) | Survival::Scaled(_) => Vec::new(),
        })
        .collect()
}

/// One curve's `∂p/∂q`, by position in its flat parameter vector, beside the
/// label each position carries.
struct CurveWeights {
    weights: Vec<f64>,
    labels: Vec<ParameterLabel>,
}

/// `∂p/∂q` for every parameter of the curve under `id`, or `None` where the
/// market lifts no rate or credit curve under it.
///
/// Read by position rather than by each parameter's risk id: an id per
/// parameter clones its curve's key every time, and the readout would pay for
/// that on every call, in proportion to the ladder.
fn quote_weights(market: &MarketContext, id: &CurveId, parallel: bool) -> Option<CurveWeights> {
    if let CurveId::Credit(entity) = id {
        let (curve, _) = market.credit_curve(entity).ok()?;
        return Some(CurveWeights {
            weights: survival_weights(&curve),
            labels: curve.parameter_labels(),
        });
    }
    let curve = market.rate_curve(id)?;
    Some(CurveWeights {
        weights: curve_weights(curve, parallel),
        labels: curve.parameter_labels(),
    })
}

/// `∂p/∂q` for one lifted input, from its curve's weights. A meeting or turn
/// knot names its event, not its position, so it is found by its label. An
/// input no curve owns — a spot, a vol node, a fixing — is read as its own
/// quote.
fn weight_of(id: &MarketInputId, curve: Option<&CurveWeights>) -> f64 {
    let Some(curve) = curve else {
        return 1.0;
    };
    let index = match id {
        MarketInputId::CurveNode { node_index, .. }
        | MarketInputId::CurveLevel { node_index, .. } => Some(*node_index),
        MarketInputId::MeetingNode { meeting, .. } => curve
            .labels
            .iter()
            .position(|label| matches!(label, ParameterLabel::Meeting(m) if m == meeting)),
        MarketInputId::TurnNode { date, .. } => curve
            .labels
            .iter()
            .position(|label| matches!(label, ParameterLabel::Turn(d) if d == date)),
        _ => None,
    };
    index
        .and_then(|i| curve.weights.get(i))
        .copied()
        .unwrap_or(1.0)
}

#[cfg(test)]
mod label_tests {
    use super::*;
    use crate::statics::collateral::CollateralSpec;
    use crate::statics::time::period::Period;

    fn usd() -> CurveId {
        CurveId::Discount(CollateralSpec::Currency("USD".parse().expect("a currency")))
    }

    fn pillar() -> Date {
        Date::new(2027, 10, 7).expect("a real date")
    }

    /// A calibration instrument quoted at a tenor reads by the tenor alone; its curve and date
    /// are the row's columns, read off the label rather than parsed out of it.
    #[test]
    fn a_tenor_point_reads_as_its_tenor() {
        let label = Label::Point {
            curve: Some(usd()),
            date: Some(pillar()),
            tenor: Some(Tenor("1Y".parse::<Period>().expect("a period"))),
            label: None,
        };
        assert_eq!(label.to_string(), "1Y");
        assert_eq!(label.curve(), Some(&usd()));
        assert_eq!(label.date(), Some(pillar()));
    }

    /// A point without a tenor keeps the curve and date in its label, in the
    /// three shapes a dated or undated, curved or uncurved input takes.
    #[test]
    fn a_point_without_a_tenor_keeps_curve_and_date() {
        let both = Label::Point {
            curve: Some(usd()),
            date: Some(pillar()),
            tenor: None,
            label: None,
        };
        assert_eq!(both.to_string(), "discount(USD)@2027-10-07");
        assert_eq!(both.curve(), Some(&usd()));
        assert_eq!(both.date(), Some(pillar()));

        let curve_only = Label::Point {
            curve: Some(usd()),
            date: None,
            tenor: None,
            label: None,
        };
        assert_eq!(curve_only.to_string(), "discount(USD)");
        assert_eq!(curve_only.date(), None);

        let date_only = Label::Point {
            curve: None,
            date: Some(pillar()),
            tenor: None,
            label: None,
        };
        assert_eq!(date_only.to_string(), "@2027-10-07");
        assert_eq!(date_only.curve(), None);
    }

    /// A total, a bucket and an uncurved group carry neither a curve nor a date.
    #[test]
    fn the_unlabelled_shapes_carry_no_curve_or_date() {
        for label in [Label::Whole, Label::Bucket("1Y-2Y"), Label::Uncurved] {
            assert_eq!(label.curve(), None, "{label}");
            assert_eq!(label.date(), None, "{label}");
        }
        assert_eq!(Label::Curve(usd()).curve(), Some(&usd()));
        assert_eq!(Label::Curve(usd()).date(), None);
    }
}

#[cfg(test)]
mod records_readings {
    //! The `Records` type's readings are the Python table's, and its `Display`
    //! is the Python `print`.
    use super::{Column, Records};
    use jiff::civil::Date;

    fn table() -> Records {
        Records::new(vec![
            ("label", Column::Text(vec!["1Y".into(), "2Y".into()])),
            ("value", Column::Number(vec![-55.24, 1_234_567.891])),
            (
                "date",
                Column::Date(vec![Date::new(2027, 10, 7).ok(), None]),
            ),
        ])
    }

    #[test]
    fn the_readings_are_the_python_tables() {
        let t = table();
        assert_eq!(t.columns().collect::<Vec<_>>(), ["label", "value", "date"]);
        assert_eq!(t.len(), 2, "len is the row count");
        assert!(!t.is_empty());
        assert_eq!(t["label"].text().unwrap(), ["1Y", "2Y"]);
        assert_eq!(t["value"].numbers().unwrap()[1], 1_234_567.891);
        assert_eq!(t["date"].dates().unwrap()[1], None);
        assert!(t.column("nonesuch").is_none());
        assert_eq!(t["value"].text(), None);
        assert_eq!(t.iter().count(), 3);
        assert_eq!(Records::new(Vec::new()).len(), 0);
    }

    #[test]
    #[should_panic(expected = "no column \"nonesuch\"; held: label, value, date")]
    fn an_unknown_column_panics_naming_the_held_ones() {
        let _ = &table()["nonesuch"];
    }

    #[test]
    fn the_table_prints_as_the_python_print_does() {
        let expected = concat!(
            " label │        value │ date       \n",
            "───────┼──────────────┼────────────\n",
            " 1Y    │       -55.24 │ 2027-10-07 \n",
            " 2Y    │ 1,234,567.89 │            ",
        );
        assert_eq!(table().to_string(), expected);
    }
}
