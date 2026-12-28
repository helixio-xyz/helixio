//! Measures and reports: the quantities a report asks for, their spellings,
//! and the rows one risk pass is read into.

use crate::core::vocabulary::impl_vocabulary;
use crate::market::frame::{Aggregation, Basis, Column, Label, Records, RiskFrame, Scale, Scales};
use crate::market::risk::{CurveId, RiskAxis, RiskError, RiskVector};
use crate::market::store::MarketContext;
use crate::qad::Tape;

use super::{Book, Preset};

/// A quantity a report asks for. Names a number; says nothing about how it is
/// computed, which is what keeps it mode-free.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Measure {
    /// Present value.
    Npv,
    /// A first-order sensitivity on one risk axis, read against a **basis**,
    /// collapsed by an **aggregation**, and reported in a **scale**.
    ///
    /// The variant carries the sensitivity's *order*; the axis carries what it
    /// is a sensitivity to, the basis carries whose quote it is expressed
    /// against, the aggregation carries how many rows it comes back as, and the
    /// scale carries the unit each row is in. A vega is therefore a `Delta` on
    /// a vol axis rather than a variant of its own, and a par DV01 is a `Delta`
    /// at [`Basis::Par`] rather than a measure of its own.
    Delta {
        /// What the sensitivity is to.
        axis: RiskAxis,
        /// Whose quote it is expressed against.
        basis: Basis,
        /// How it is collapsed for reporting.
        aggregation: Aggregation,
        /// The unit, where the caller stated one. `None` leaves it to the
        /// book's [`Scales`], then to the preset it was asked through, then to
        /// [`Scale::Unit`] — see [`Request`].
        scale: Option<Scale>,
    },
    /// A sensitivity no single risk pass produces. Named so that the catalogue
    /// lists it beside its risk-pass sibling; [`report`] refuses it, naming the
    /// method that computes it.
    Bumped(BumpedKind),
}

/// A sensitivity computed outside the one risk pass a report takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BumpedKind {
    /// A central-difference parallel shift of each base-correlation skew.
    Correlation,
    /// A central-difference recovery bump, the survival curve held.
    Recovery,
    /// A central-difference recovery bump, the CDS quotes held.
    QuoteHeldRecovery,
    /// Vega per quoted swaption, through a Hull-White fit.
    MarketVega,
}

impl BumpedKind {
    /// The `Book` call that computes it, on both surfaces: a
    /// [`credit_bumps`](Book::credit_bumps) kind, or `market_vega`.
    #[must_use]
    pub fn method(self) -> &'static str {
        match self {
            BumpedKind::Correlation => "credit_bumps(\"correlation\")",
            BumpedKind::Recovery => "credit_bumps(\"recovery\")",
            BumpedKind::QuoteHeldRecovery => "credit_bumps(\"recovery-quote-held\")",
            BumpedKind::MarketVega => "market_vega",
        }
    }

    /// The axis whose market inputs it moves.
    #[must_use]
    pub fn axis(self) -> RiskAxis {
        match self {
            BumpedKind::Correlation => RiskAxis::Correlation,
            BumpedKind::Recovery | BumpedKind::QuoteHeldRecovery => RiskAxis::Recovery,
            BumpedKind::MarketVega => RiskAxis::RateVol,
        }
    }
}

impl Measure {
    /// Every measure that is a member rather than a built value: the present
    /// value. A sensitivity is built by [`sensitivity`](Self::sensitivity).
    pub fn members() -> &'static [Self] {
        &[Measure::Npv]
    }

    /// The measure a grammar spelling names: `str::parse` under the name
    /// every vocabulary reads it by.
    ///
    /// # Errors
    /// A spelling the grammar does not read.
    pub fn parse(spelling: &str) -> Result<Self, <Self as std::str::FromStr>::Err> {
        spelling.parse()
    }

    /// A first-order sensitivity with every part stated: what the grammar
    /// spells `delta:<axis>:<basis>:<aggregation>[:<scale>]`.
    #[must_use]
    pub fn sensitivity(
        axis: RiskAxis,
        basis: Basis,
        aggregation: Aggregation,
        scale: Option<Scale>,
    ) -> Self {
        Measure::Delta {
            axis,
            basis,
            aggregation,
            scale,
        }
    }

    /// This measure read per basis point: the same rows, each × 1e-4.
    #[must_use]
    pub fn per_basis_point(self) -> Self {
        self.at(Scale::Bp)
    }

    /// The axis's exposure at the curve-node basis, as one number — the reading
    /// a bare `delta:<axis>` names.
    #[must_use]
    pub fn delta(axis: RiskAxis) -> Self {
        Measure::Delta {
            axis,
            basis: Basis::Zero,
            aggregation: Aggregation::Total,
            scale: None,
        }
    }

    /// The axis's exposure attributed to the instruments that calibrated it —
    /// one row per calibration instrument of each contributing curve's ladder.
    #[must_use]
    pub fn par_ladder(axis: RiskAxis) -> Self {
        Measure::Delta {
            axis,
            basis: Basis::Par,
            aggregation: Aggregation::Ladder,
            scale: None,
        }
    }

    /// This measure reported in `scale`. A value and a bumped measure carry no
    /// scale and are returned as they are.
    #[must_use]
    pub fn at(self, scale: Scale) -> Self {
        match self {
            Measure::Delta {
                axis,
                basis,
                aggregation,
                ..
            } => Measure::Delta {
                axis,
                basis,
                aggregation,
                scale: Some(scale),
            },
            other => other,
        }
    }

    /// This measure with no stated scale — the point in measure space, which
    /// is what names it.
    #[must_use]
    pub fn unscaled(self) -> Self {
        match self {
            Measure::Delta {
                axis,
                basis,
                aggregation,
                ..
            } => Measure::Delta {
                axis,
                basis,
                aggregation,
                scale: None,
            },
            other => other,
        }
    }

    /// The scale the caller stated, if any.
    #[must_use]
    pub fn scale(self) -> Option<Scale> {
        match self {
            Measure::Delta { scale, .. } => scale,
            Measure::Npv | Measure::Bumped(_) => None,
        }
    }

    /// The axis the measure reads, or `None` for a value.
    #[must_use]
    pub fn axis(self) -> Option<RiskAxis> {
        match self {
            Measure::Npv => None,
            Measure::Delta { axis, .. } => Some(axis),
            Measure::Bumped(kind) => Some(kind.axis()),
        }
    }

    /// The preset naming this measure's point, disregarding its scale.
    #[must_use]
    pub fn preset(self) -> Option<&'static Preset> {
        let point = self.unscaled();
        Preset::ALL.iter().find(|p| p.measure() == point)
    }

    /// What a report row is keyed by: the preset's name where the measure is a
    /// preset, and its unscaled spelling otherwise. Unscaled, because a row
    /// states its scale in a column of its own — so rescaling a preset does
    /// not rename it.
    #[must_use]
    pub fn name(self) -> String {
        self.preset()
            .map_or_else(|| self.unscaled().to_string(), |p| p.name().to_owned())
    }
}

/// The one spelling of a measure: `npv`, `delta:<axis>` in the axis's own
/// spelling with its basis, aggregation and stated scale, or a bumped measure's
/// catalogue name — what a caller writes.
impl std::fmt::Display for Measure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Measure::Npv => f.write_str("npv"),
            // Each segment is written only where it departs from the default,
            // so the shortest spelling is the commonest one and a measure at
            // its defaults spells itself without the trailing segments.
            Measure::Delta {
                axis,
                basis,
                aggregation,
                scale,
            } => {
                write!(f, "delta:{axis}")?;
                if *basis != Basis::Zero || *aggregation != Aggregation::Total {
                    write!(f, ":{basis}")?;
                }
                if *aggregation != Aggregation::Total {
                    write!(f, ":{aggregation}")?;
                }
                if let Some(scale) = scale {
                    write!(f, ":{scale}")?;
                }
                Ok(())
            }
            Measure::Bumped(kind) => f.write_str(
                Preset::ALL
                    .iter()
                    .find(|p| p.measure() == Measure::Bumped(*kind))
                    .map_or_else(|| kind.method(), Preset::name),
            ),
        }
    }
}

/// A spelling that names no measure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasureParseError(pub String);

impl std::fmt::Display for MeasureParseError {
    /// Every accepted set is read from its vocabulary's declaration, so the
    /// message cannot advertise a spelling the parser refuses.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is not a measure; accepted: npv, a preset in {}, or \
             delta:<axis>[:<basis>[:<aggregation>]][:<scale>] for an axis in {}, a basis in {}, \
             an aggregation in {}, and a scale in {} or x<factor>",
            self.0,
            Preset::ACCEPTED.join(", "),
            RiskAxis::ACCEPTED.join(", "),
            Basis::ACCEPTED.join(", "),
            Aggregation::ACCEPTED.join(", "),
            Scale::ACCEPTED.join(", "),
        )
    }
}

impl std::error::Error for MeasureParseError {}

/// The inverse of [`Display`](std::fmt::Display), and a preset's name besides.
impl std::str::FromStr for Measure {
    type Err = MeasureParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("npv") {
            return Ok(Measure::Npv);
        }
        // Case folds here as in every segment below: `DELTA:rate` is `delta:rate`.
        let rest = s
            .get(..6)
            .filter(|prefix| prefix.eq_ignore_ascii_case("delta:"))
            .map(|_| &s[6..]);
        let Some(rest) = rest else {
            return s
                .parse::<Preset>()
                .map(|p| p.measure())
                .map_err(|_| MeasureParseError(s.to_owned()));
        };
        let mut segments: Vec<&str> = rest.split(':').collect();
        // The scale is the last segment when present, whatever was omitted
        // before it: `delta:rate:bp` and `delta:rate:par:ladder:bp` both end in
        // one. No scale spelling is a basis or an aggregation, so taking it
        // first leaves the grammar below unchanged.
        let scale = match segments.last() {
            // `recognize`, not `parse`: a last segment that is no scale
            // (`ladder`) must not build an error only to drop it.
            Some(last) if segments.len() > 1 => Scale::recognize(last).inspect(|_| {
                segments.pop();
            }),
            _ => None,
        };
        let mut parts = segments.into_iter();
        let axis: RiskAxis = parts
            .next()
            .and_then(|a| a.parse().ok())
            .ok_or_else(|| MeasureParseError(s.to_owned()))?;
        // Omitted trailing parts take the default reading, so `delta:rate`
        // is a complete spelling.
        let basis = match parts.next() {
            None => Basis::Zero,
            Some(b) => b.parse().map_err(|_| MeasureParseError(s.to_owned()))?,
        };
        let aggregation = match parts.next() {
            None => Aggregation::Total,
            Some(a) => a.parse().map_err(|_| MeasureParseError(s.to_owned()))?,
        };
        if parts.next().is_some() {
            return Err(MeasureParseError(s.to_owned()));
        }
        Ok(Measure::Delta {
            axis,
            basis,
            aggregation,
            scale,
        })
    }
}

/// A measure as a report is asked for it: the measure, and the default scale of
/// the preset it was asked through, if it was.
///
/// The default follows the **route**, not the point. `PAR_LADDER` asked by name
/// reports per basis point; the same point spelled `delta:rate:par:ladder`
/// reports per unit — a spelling alone never silently changes the number it
/// names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Request {
    /// What is measured.
    pub measure: Measure,
    /// The scale the preset it was asked through defaults to.
    pub preset_default: Option<Scale>,
}

impl Request {
    /// The scale the row is reported in: the measure's own, then `scales`' for
    /// the axis's kind, then the preset's default, then [`Scale::Unit`].
    #[must_use]
    pub fn resolve(&self, scales: &Scales) -> Scale {
        self.measure
            .scale()
            .or_else(|| {
                self.measure
                    .axis()
                    .and_then(|axis| scales.get(axis.quantity_kind()))
            })
            .or(self.preset_default)
            .unwrap_or_default()
    }
}

impl From<Measure> for Request {
    fn from(measure: Measure) -> Self {
        Request {
            measure,
            preset_default: None,
        }
    }
}

impl From<Preset> for Request {
    fn from(preset: Preset) -> Self {
        Request {
            measure: preset.measure(),
            preset_default: Some(preset.default_scale()),
        }
    }
}

impl From<&Preset> for Request {
    fn from(preset: &Preset) -> Self {
        Request::from(*preset)
    }
}

/// A preset's name asks through the preset; anything else is a measure's
/// spelling.
impl std::str::FromStr for Request {
    type Err = MeasureParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<Preset>() {
            Ok(preset) => Ok(preset.into()),
            Err(_) => s.parse::<Measure>().map(Request::from),
        }
    }
}

/// The P&L of a unit parallel move of `axis`'s **quote**, from the risk
/// vector a pass already produced.
///
/// The chain rule over the entries belonging to `axis`: each is weighted by
/// `∂p/∂q`, the move a unit quote move makes in the parameter the ladder
/// differentiated. A discount or projection curve stores **log discount
/// factors** and a survival curve `ln S`, so a unit parallel move of the
/// quote they are read in — a zero rate, a hazard — sends the pillar at `τ`
/// years by `−τ`. Every other lifted input already is its own quote — a repo
/// quote, a spread pillar, an inflation level, an FX spot, a vol node — and
/// is weighted by one.
///
/// A derivative, not a bump: the result is per unit quote, so `× 1e-4` is the
/// per-basis-point figure. It agrees with the same move applied as a
/// [`Scenario`](super::Scenario) to the second order that separates a
/// derivative from a finite difference.
///
/// The arithmetic itself lives on [`RiskFrame`], which owns this reading and
/// the par one together so the two cannot drift: a par ladder that did not sum
/// to its own zero total would be two answers to one question.
#[must_use]
pub fn quote_delta(risk: &RiskVector, market: &MarketContext, axis: RiskAxis) -> f64 {
    RiskFrame::new(risk, 0.0, market)
        .read(axis, Basis::Zero, Aggregation::Total, Scale::Unit)
        .map_or(0.0, |rows| rows.first().map_or(0.0, |(_, v)| *v))
}

/// One report row.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What was measured, as it was asked for.
    pub measure: Measure,
    /// Which of the measure's rows this is: [`Label::Whole`] where the measure
    /// produces one number, and the curve, bucket or ladder point otherwise.
    pub label: Label,
    /// The number.
    pub value: f64,
    /// The unit `value` is in, resolved — never left unstated, so a row cannot
    /// be read in the wrong one.
    pub scale: Scale,
}

/// Evaluates `measures` over `book` against `market`, from **one** risk pass.
///
/// Every delta comes out of the same sweep as the value: asking for six axes
/// costs one pass, not six, because the sweep produces the whole vector and each
/// measure is a reduction over it.
///
/// A list that asks for no derivative costs no pass: the value is the
/// passive valuation's, the same number to the bit, and `tape` is not
/// touched. The pass, where one is made, is the single recording on `tape`
/// whatever the book's size; [`Book::report_on`] is the form that splits a
/// large book into blocks.
///
/// # Errors
/// [`RiskError`] from the valuation or the read-back.
///
/// # Panics
/// If another recording is already open on this thread.
pub fn report<R: Into<Request> + Copy>(
    book: &Book,
    market: &MarketContext,
    tape: &mut Tape<f64>,
    measures: &[R],
) -> Result<Vec<Row>, RiskError> {
    report_from(book, market, measures, || book.risk_with(market, tape))
}

/// Refuses a list holding a bumped measure, which no single risk pass answers.
pub(super) fn in_one_pass(requests: &[Request]) -> Result<(), RiskError> {
    for request in requests {
        if let Measure::Bumped(kind) = request.measure {
            return Err(RiskError::NotInOnePass {
                measure: request.measure.preset().map_or("bumped", Preset::name),
                method: kind.method(),
            });
        }
    }
    Ok(())
}

/// [`report`] over whichever risk pass `risk` makes, called at most once and
/// not at all where no measure asked for is a derivative: a report of values
/// alone is the passive valuation, the same number without a recording.
pub(super) fn report_from<R: Into<Request> + Copy>(
    book: &Book,
    market: &MarketContext,
    measures: &[R],
    risk: impl FnOnce() -> Result<(f64, RiskVector), RiskError>,
) -> Result<Vec<Row>, RiskError> {
    let requests: Vec<Request> = measures.iter().map(|m| (*m).into()).collect();
    // Refused before the pass: a report is one pass, and a list that cannot be
    // one should not pay for it first.
    in_one_pass(&requests)?;
    if requests.iter().all(|r| matches!(r.measure, Measure::Npv)) {
        let npv = book.npv_on(market)?;
        return Ok(requests
            .iter()
            .map(|request| Row {
                measure: request.measure,
                label: Label::Whole,
                value: npv,
                scale: Scale::Unit,
            })
            .collect());
    }
    let (npv, risk) = risk()?;
    rows_of(&requests, &book.scales, market, npv, &risk)
}

/// The rows `requests` read off one risk pass's value and vector.
pub(super) fn rows_of(
    requests: &[Request],
    scales: &Scales,
    market: &MarketContext,
    npv: f64,
    risk: &RiskVector,
) -> Result<Vec<Row>, RiskError> {
    let frame = RiskFrame::new(risk, npv, market);
    let mut rows = Vec::with_capacity(requests.len());
    for request in requests {
        let scale = request.resolve(scales);
        match request.measure {
            Measure::Npv => rows.push(Row {
                measure: request.measure,
                label: Label::Whole,
                value: npv,
                scale: Scale::Unit,
            }),
            Measure::Delta {
                axis,
                basis,
                aggregation,
                ..
            } => rows.extend(
                frame
                    .read(axis, basis, aggregation, scale)?
                    .into_iter()
                    .map(|(label, value)| Row {
                        measure: request.measure,
                        label,
                        value,
                        scale,
                    }),
            ),
            Measure::Bumped(_) => unreachable!("refused before the pass"),
        }
    }
    Ok(rows)
}

/// Every curve `market` holds, under every identity it is held by.
pub(super) fn held_curves(market: &MarketContext) -> Vec<CurveId> {
    let mut held: Vec<CurveId> = market.curves().into_iter().map(|(id, _)| id).collect();
    held.extend(
        market
            .credit_curves()
            .into_iter()
            .map(|(entity, _, _)| CurveId::Credit(entity)),
    );
    held.extend(
        market
            .inflation_curves()
            .into_iter()
            .map(|(index, _)| CurveId::Inflation(index)),
    );
    held
}

/// A report's rows as records: what was measured, which row of it — the
/// measure's own name in lower case where the measure is one number with no
/// rows of its own — the number and its unit, then the curve and pillar date
/// the row was reached under where it was reached under one — empty text and
/// an absent date otherwise. The two come after `scale`, so the first four
/// columns read by position are the same with or without them.
#[must_use]
pub fn report_records(rows: &[Row]) -> Records {
    // A ladder's rows sit on one measure, scale and curve for as long as the
    // ladder runs, so each is spelled where it changes and copied between.
    let measures = spelled(rows.iter().map(|r| r.measure), |m| m.name());
    let labels = rows
        .iter()
        .zip(&measures)
        .map(|(r, measure)| match r.label.to_string() {
            label if label.is_empty() => measure.to_lowercase(),
            label => label,
        })
        .collect();
    Records::new(vec![
        ("measure", Column::Text(measures)),
        ("label", Column::Text(labels)),
        (
            "value",
            Column::Number(rows.iter().map(|r| r.value).collect()),
        ),
        (
            "scale",
            Column::Text(spelled(rows.iter().map(|r| r.scale), ToString::to_string)),
        ),
        (
            "curve",
            Column::Text(spelled(rows.iter().map(|r| r.label.curve()), |curve| {
                curve.map_or_default(ToString::to_string)
            })),
        ),
        (
            "date",
            Column::Date(rows.iter().map(|r| r.label.date()).collect()),
        ),
    ])
}

/// Each of `items` as `spell` writes it, written once per run of equals.
fn spelled<T: PartialEq>(
    items: impl Iterator<Item = T>,
    spell: impl Fn(&T) -> String,
) -> Vec<String> {
    let mut last: Option<T> = None;
    let mut out: Vec<String> = Vec::with_capacity(items.size_hint().0);
    for item in items {
        let text = match out.last() {
            Some(text) if last.as_ref() == Some(&item) => text.clone(),
            _ => spell(&item),
        };
        out.push(text);
        last = Some(item);
    }
    out
}

/// A bumped sensitivity a book computes outside its one risk pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sensitivity {
    /// Each credit index's base correlation, bumped in parallel.
    Correlation,
    /// Each entity's market recovery, survival curve held.
    Recovery,
    /// Each entity's market recovery, CDS quotes held.
    RecoveryQuoteHeld,
}

impl_vocabulary! {
    Sensitivity, "sensitivity";
    Correlation       => "correlation";
    Recovery          => "recovery";
    RecoveryQuoteHeld => "recovery_quote_held";
}

#[cfg(test)]
mod measure_value_tests {
    use super::super::Selector;
    use super::*;
    use std::str::FromStr;

    /// The refusal lists the axes from the vocabulary, so every axis there
    /// is — the ones added since the list was last written by hand too — is
    /// offered to a caller whose selector selects nothing.
    #[test]
    fn an_unknown_selector_is_refused_naming_every_axis() {
        let text = Selector::from_str("ratez")
            .expect_err("no such selector")
            .to_string();
        for axis in RiskAxis::members() {
            assert!(
                text.contains(&format!("{}, ", axis.code()))
                    || text.contains(&format!("{})", axis.code())),
                "{} is missing from: {text}",
                axis.code()
            );
        }
    }

    #[test]
    fn the_full_constructor_prints_the_grammar_and_parses_back() {
        let m = Measure::sensitivity(
            RiskAxis::Rate,
            Basis::Par,
            Aggregation::Ladder,
            Some(Scale::Bp),
        );
        assert_eq!(m.to_string(), "delta:rate:par:ladder:bp");
        assert_eq!(Measure::from_str(&m.to_string()).unwrap(), m);
        let bare = Measure::sensitivity(RiskAxis::Credit, Basis::Zero, Aggregation::Total, None);
        assert_eq!(bare.to_string(), "delta:credit");
        assert_eq!(bare, Measure::delta(RiskAxis::Credit));
        for axis in RiskAxis::ALL {
            assert_eq!(RiskAxis::from_str(axis.code()).unwrap(), axis);
        }
        for b in [Basis::Zero, Basis::Par] {
            assert_eq!(Basis::from_str(b.code()).unwrap(), b);
        }
        for a in [
            Aggregation::Total,
            Aggregation::Bucketed,
            Aggregation::ByCurve,
            Aggregation::Ladder,
        ] {
            assert_eq!(Aggregation::from_str(a.code()).unwrap(), a);
        }
    }

    /// A scale may end a spelling whatever was omitted before it, and renders
    /// back in the same compact form.
    #[test]
    fn a_scale_ends_a_compact_spelling() {
        let m: Measure = "delta:rate:bp".parse().unwrap();
        assert_eq!(m, Measure::delta(RiskAxis::Rate).per_basis_point());
        assert_eq!(m.to_string(), "delta:rate:bp");
        let natural: Measure = "delta:rate:natural".parse().unwrap();
        assert_eq!(natural.scale(), Some(Scale::Unit));
        assert!(
            "delta:bp".parse::<Measure>().is_err(),
            "a scale is not an axis"
        );
    }
}
