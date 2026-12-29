//! First-exercise probabilities and critical rates on the Hull–White lattice.
//!
//! A second, passive reading of the rollback a Bermudan is priced with. The
//! price never runs this code, so asking for it changes neither value nor risk.
use super::portfolio::event_grid;
use super::{
    BermudanSwaption, DiscretizedAsset, DiscretizedBermudan, HullWhiteLattice, PricingError,
    PricingView, hull_white_parameters,
};
use crate::market::frame::{Column, Records};
use crate::models::lattice::ExerciseMass;
use crate::{AnyInstrument, CallableBy, MarketContext};
use jiff::civil::Date;
use std::cell::RefCell;

/// The exercise decision at every node of one slice, lowest rate first.
pub(super) type Decisions = Vec<(usize, Vec<bool>)>;

/// An asset that prices as the one it wraps and records where the wrapped
/// asset replaced the continuation value.
struct Recorder<'a, A> {
    asset: &'a A,
    taken: RefCell<Decisions>,
}

impl<A: DiscretizedAsset<f64>> DiscretizedAsset<f64> for Recorder<'_, A> {
    fn last_step(&self) -> usize {
        self.asset.last_step()
    }

    fn adjusts_at(&self, step: usize) -> bool {
        self.asset.adjusts_at(step)
    }

    fn adjust_values(&self, step: usize, tree: &HullWhiteLattice<f64>, values: &mut [f64]) {
        if !self.asset.adjusts_at(step) {
            return;
        }
        let continuation = values.to_vec();
        self.asset.adjust_values(step, tree, values);
        // The pricer replaces a value only where exercise is strictly larger,
        // so an exact tie is not a decision to exercise.
        let taken = values.iter().zip(&continuation).map(|(v, c)| v > c);
        self.taken.borrow_mut().push((step, taken.collect()));
    }
}

/// The root value, and the decisions behind it in ascending step order.
pub(super) fn decisions<A: DiscretizedAsset<f64>>(
    tree: &HullWhiteLattice<f64>,
    asset: &A,
) -> (f64, Decisions) {
    let recorder = Recorder {
        asset,
        taken: RefCell::new(Vec::new()),
    };
    let value = tree.rollback(&recorder, 0.0);
    let mut taken = recorder.taken.into_inner();
    taken.reverse();
    (value, taken)
}

/// Contiguous runs of exercising nodes, as inclusive index pairs.
pub(super) fn runs(taken: &[bool]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (i, _) in taken.iter().enumerate().filter(|(_, t)| **t) {
        match out.last_mut() {
            Some((_, end)) if *end + 1 == i => *end = i,
            _ => out.push((i, i)),
        }
    }
    out
}

/// A slice's short rates on the market's instantaneous `forward`, ascending.
/// Inverts the forward shift `swap_value` uses: the fitted one-step rate
/// reflects rounding grid times to civil discount dates.
pub(super) fn market_rates(tree: &HullWhiteLattice<f64>, step: usize, forward: f64) -> Vec<f64> {
    let shift = tree.implied_forward(step) - forward;
    tree.levels(step)
        .map(|j| tree.node_rate(step, j) - shift)
        .collect()
}

/// The shape of a slice's exercise region.
fn shape(runs: &[(usize, usize)], nodes: usize) -> &'static str {
    match runs {
        [] => "none",
        [(0, end)] if end + 1 == nodes => "all",
        [(0, _)] => "below",
        [(_, end)] if end + 1 == nodes => "above",
        [_] => "between",
        _ => "disconnected",
    }
}

/// One slice that carries a decision.
struct Slice {
    mass: ExerciseMass,
    region: &'static str,
    /// Inclusive exercising rates, absent on a side that runs off the lattice.
    intervals: Vec<(f64, f64)>,
    /// Node spacing, in short rate.
    rate_step: f64,
}

/// A contract exercise date, with its slice where a decision is still open.
struct Row {
    date: Date,
    status: &'static str,
    slice: Option<Slice>,
}

fn rows(
    option: &BermudanSwaption,
    view: &PricingView<'_, f64>,
    steps: Option<u32>,
) -> Result<Vec<Row>, PricingError> {
    let mut rows: Vec<Row> = option
        .exercise_dates
        .iter()
        .map(|&date| Row {
            date,
            status: if date <= view.as_of {
                "expired"
            } else {
                "nothing_to_enter"
            },
            slice: None,
        })
        .collect();
    let Some(mut grid) = option.exercise_grid(view.as_of)? else {
        return Ok(rows);
    };
    if steps.is_some() {
        // The same anchors the default grid carries.
        let last = grid.dates[grid.n_steps()];
        let mut anchors = option.exercise_dates.clone();
        let payments = option.underlying.fixed_periods();
        anchors.extend(payments.into_iter().map(|p| p.1).filter(|d| *d < last));
        grid = event_grid(view.as_of, anchors, steps)?;
    }
    let params = hull_white_parameters(view, "BermudanSwaption")?;
    let asset = DiscretizedBermudan::assemble(option, &grid, view, &params)?;
    if asset.exercises.is_empty() {
        return Ok(rows);
    }
    let tree = HullWhiteLattice::build(params, grid, &view.disc)?;
    let (_, taken) = decisions(&tree, &asset);
    let masses = tree.first_exercise(&taken);
    for (((step, forward, _), (_, taken)), mass) in asset.exercises.iter().zip(&taken).zip(masses) {
        let date = tree.grid().dates[*step];
        let Some(row) = rows.iter_mut().find(|r| r.date == date) else {
            continue;
        };
        let rates = market_rates(&tree, *step, *forward);
        let runs = runs(taken);
        let top = rates.len() - 1;
        row.status = "live";
        row.slice = Some(Slice {
            mass,
            region: shape(&runs, rates.len()),
            intervals: runs
                .iter()
                .map(|&(a, b)| {
                    (
                        if a == 0 { f64::NAN } else { rates[a] },
                        if b == top { f64::NAN } else { rates[b] },
                    )
                })
                .collect(),
            rate_step: tree.node_rate(*step, 1) - tree.node_rate(*step, 0),
        });
    }
    Ok(rows)
}

fn text(value: &str, n: usize) -> Column {
    Column::Text(vec![value.to_owned(); n])
}

fn probability_records(rows: &[Row], by: CallableBy) -> Records {
    let n = rows.len();
    let mut columns: [Vec<f64>; 5] = Default::default();
    let mut alive = 1.0;
    for row in rows {
        let cells = match &row.slice {
            Some(Slice { mass, .. }) => {
                let before = mass.exercised + mass.surviving;
                alive = mass.surviving;
                let conditional = if before > 0.0 {
                    mass.exercised / before
                } else {
                    f64::NAN
                };
                [before, mass.exercised, conditional, alive, mass.digital]
            }
            None => [alive, 0.0, f64::NAN, alive, 0.0],
        };
        for (column, cell) in columns.iter_mut().zip(cells) {
            column.push(cell);
        }
    }
    let [before, first, conditional, after, digital] = columns;
    Records::new(vec![
        (
            "exercise_date",
            Column::Date(rows.iter().map(|r| Some(r.date)).collect()),
        ),
        (
            "status",
            Column::Text(rows.iter().map(|r| r.status.to_owned()).collect()),
        ),
        ("exercised_by", text(by.code(), n)),
        ("measure", text("risk_neutral", n)),
        ("surviving_before", Column::Number(before)),
        ("first_exercise_probability", Column::Number(first)),
        ("conditional_probability", Column::Number(conditional)),
        ("surviving_after", Column::Number(after)),
        (
            "never_exercised_probability",
            Column::Number(vec![alive; n]),
        ),
        ("digital_value", Column::Number(digital)),
    ])
}

fn boundary_records(rows: &[Row], by: CallableBy) -> Records {
    let (mut dates, mut status, mut region) = (Vec::new(), Vec::new(), Vec::new());
    let mut numbers: [Vec<f64>; 4] = Default::default();
    for row in rows {
        let (name, step) = row
            .slice
            .as_ref()
            .map_or(("", f64::NAN), |s| (s.region, s.rate_step));
        let mut push = |cells: [f64; 4]| {
            dates.push(Some(row.date));
            status.push(row.status.to_owned());
            region.push(name.to_owned());
            for (column, cell) in numbers.iter_mut().zip(cells) {
                column.push(cell);
            }
        };
        let intervals = row.slice.as_ref().map_or(&[][..], |s| &s.intervals);
        if intervals.is_empty() {
            push([f64::NAN, f64::NAN, f64::NAN, step]);
        }
        let mut number = 0.0;
        for &(low, high) in intervals {
            number += 1.0;
            push([number, low, high, step]);
        }
    }
    let n = dates.len();
    let [number, low, high, step] = numbers;
    Records::new(vec![
        ("exercise_date", Column::Date(dates)),
        ("status", Column::Text(status)),
        ("exercised_by", text(by.code(), n)),
        ("region", Column::Text(region)),
        ("interval", Column::Number(number)),
        ("lower_rate", Column::Number(low)),
        ("upper_rate", Column::Number(high)),
        ("rate_step", Column::Number(step)),
    ])
}

impl AnyInstrument {
    fn exercise_rows(
        &self,
        market: &MarketContext,
        steps: Option<u32>,
        entry_point: &'static str,
    ) -> Result<(Vec<Row>, CallableBy), PricingError> {
        let (option, by) = match self {
            Self::BermudanSwaption(option) => (&**option, CallableBy::Holder),
            Self::CallableSwap(swap) => (&swap.cancellation, swap.callable_by),
            _ => {
                return Err(PricingError::UnsupportedForProduct {
                    entry_point,
                    product: self.product_name(),
                });
            }
        };
        let rows = self.priced(market, |_, view| rows(option, view, steps))?;
        Ok((rows, by))
    }

    /// When a Bermudan swaption, or a callable swap's cancellation right, is
    /// first exercised: one row per contract exercise date.
    ///
    /// Probabilities are undiscounted and under the model's `risk_neutral`
    /// measure (money-market numeraire), not real-world forecasts.
    /// `surviving_before` splits into `first_exercise_probability` and
    /// `surviving_after`. The first-exercise column and
    /// `never_exercised_probability`, repeated on each row, sum to one.
    /// `conditional_probability` is given survival to the date, `NaN` where
    /// nothing survives or no decision is open. `digital_value` is not a
    /// probability: it is the present value of one unit of currency paid on
    /// the date if the right is first exercised then.
    ///
    /// `status` is `live`, `expired` for a date on or before the market's, or
    /// `nothing_to_enter` where no fixed period is left. `exercised_by` is the
    /// side that decides: `holder` or `counterparty`. The policy is the
    /// price's own, and a tie continues.
    ///
    /// `steps` is the total number of lattice steps; `None` is the grid the
    /// price uses.
    ///
    /// # Errors
    /// Other products, missing market inputs and step counts the event dates
    /// cannot carry.
    pub fn exercise_probabilities(
        &self,
        market: &MarketContext,
        steps: Option<u32>,
    ) -> Result<Records, PricingError> {
        let (rows, by) = self.exercise_rows(market, steps, "exercise_probabilities")?;
        Ok(probability_records(&rows, by))
    }

    /// The short rates at which a Bermudan swaption, or a callable swap's
    /// cancellation right, is exercised: one row per exercise date and
    /// interval, ascending.
    ///
    /// `region` is `none`, `all`, `above` (one critical rate, `lower_rate`),
    /// `below` (one critical rate, `upper_rate`), `between`, or
    /// `disconnected`, which takes a row per interval; it is empty where no
    /// decision is open. A bound is `NaN` where the interval runs off the
    /// lattice, so `none` and `all` state no critical rate.
    ///
    /// Rates are decimal instantaneous short rates on the market's forward.
    /// Bounds are the outermost exercising nodes: the model's critical rate
    /// lies within one `rate_step`, the node spacing, outside them.
    ///
    /// # Errors
    /// As [`exercise_probabilities`](Self::exercise_probabilities).
    pub fn exercise_boundaries(
        &self,
        market: &MarketContext,
        steps: Option<u32>,
    ) -> Result<Records, PricingError> {
        let (rows, by) = self.exercise_rows(market, steps, "exercise_boundaries")?;
        Ok(boundary_records(&rows, by))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::family::Curve;
    use crate::models::lattice::TimeGrid;

    type Payoff = fn(i64) -> f64;

    /// Pays a stated amount per node on stated steps, by the pricer's rule.
    struct Stated(Vec<(usize, Payoff)>);

    impl DiscretizedAsset<f64> for Stated {
        fn last_step(&self) -> usize {
            self.0.last().map_or(0, |e| e.0)
        }
        fn adjusts_at(&self, step: usize) -> bool {
            self.0.iter().any(|e| e.0 == step)
        }
        fn adjust_values(&self, step: usize, tree: &HullWhiteLattice<f64>, values: &mut [f64]) {
            let Some((_, pays)) = self.0.iter().find(|e| e.0 == step) else {
                return;
            };
            for (j, v) in tree.levels(step).zip(values) {
                if pays(j) > *v {
                    *v = pays(j);
                }
            }
        }
    }

    fn tree() -> HullWhiteLattice<f64> {
        let start = crate::dates::from_ymd(2026, 1, 1).expect("a date");
        let end = crate::dates::from_ymd(2028, 1, 1).expect("a date");
        let curve = Curve::flat(start, 0.03, crate::DayCountFraction::Act365Fixed).expect("flat");
        HullWhiteLattice::build(
            crate::HullWhiteParameters::flat(0.03, 0.01),
            TimeGrid::build(start, end, 2).expect("a grid"),
            &curve.view::<f64>(),
        )
        .expect("fits")
    }

    /// One step reaches levels −1, 0, 1 with 1/6, 2/3, 1/6 from the root.
    #[test]
    fn an_exact_tie_continues() {
        let tree = tree();
        // Terminal continuation is exactly zero, and so is the middle payoff.
        let (_, taken) = decisions(&tree, &Stated(vec![(1, |j| if j > 0 { 1.0 } else { 0.0 })]));
        assert_eq!(taken, [(1, vec![false, false, true])]);
        let mass = &tree.first_exercise(&taken)[0];
        assert!((mass.exercised - 1.0 / 6.0).abs() < 1e-15);
        assert!((mass.surviving - 5.0 / 6.0).abs() < 1e-15);
        let (_, none) = decisions(&tree, &Stated(vec![(1, |_| 0.0)]));
        assert_eq!(none, [(1, vec![false; 3])]);
    }

    #[test]
    fn nothing_is_left_after_a_date_that_always_exercises() {
        let tree = tree();
        let (_, taken) = decisions(&tree, &Stated(vec![(1, |_| 5.0), (3, |_| 1.0)]));
        let masses = tree.first_exercise(&taken);
        assert!((masses[0].exercised - 1.0).abs() < 1e-15);
        assert_eq!(masses[0].surviving.to_bits(), 0.0_f64.to_bits());
        assert_eq!(masses[1].exercised.to_bits(), 0.0_f64.to_bits());
        // One unit paid at the first step is the discount factor to it.
        let paid = tree.rollback(&Stated(vec![(1, |_| 1.0)]), 0.0);
        assert!((masses[0].digital - paid).abs() < 1e-15);
        let row = |mass, day| Row {
            date: crate::dates::from_ymd(2027, 1, day).expect("a date"),
            status: "live",
            slice: Some(Slice {
                mass,
                region: "all",
                intervals: Vec::new(),
                rate_step: 0.0,
            }),
        };
        let mut masses = masses.into_iter();
        let rows = [
            row(masses.next().expect("first"), 1),
            row(masses.next().expect("second"), 2),
        ];
        let table = probability_records(&rows, CallableBy::Holder);
        let conditional = table["conditional_probability"].numbers().expect("numbers");
        assert!((conditional[0] - 1.0).abs() < 1e-15 && conditional[1].is_nan());
    }

    #[test]
    fn recording_leaves_the_value_to_the_bit() {
        let tree = tree();
        let asset = Stated(vec![
            (1, |j| if j == 0 { 0.3 } else { 0.0 }),
            (4, |j| if j.abs() > 1 { 1.0 } else { 0.0 }),
        ]);
        let (value, taken) = decisions(&tree, &asset);
        assert_eq!(value.to_bits(), tree.rollback(&asset, 0.0).to_bits());
        assert_eq!(taken.iter().map(|t| t.0).collect::<Vec<_>>(), [1, 4]);
        let last = &taken[1].1;
        assert_eq!(shape(&runs(last), last.len()), "disconnected");
    }

    #[test]
    fn every_region_shape_is_told_apart() {
        for (nodes, want, name) in [
            ("...", vec![], "none"),
            ("xxx", vec![(0, 2)], "all"),
            ("x", vec![(0, 0)], "all"),
            ("xx.", vec![(0, 1)], "below"),
            ("..x", vec![(2, 2)], "above"),
            (".x.", vec![(1, 1)], "between"),
            ("x.x", vec![(0, 0), (2, 2)], "disconnected"),
        ] {
            let taken: Vec<bool> = nodes.chars().map(|c| c == 'x').collect();
            assert_eq!(runs(&taken), want, "{nodes}");
            assert_eq!(shape(&want, taken.len()), name, "{nodes}");
        }
    }
}
