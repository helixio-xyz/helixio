//! First-exercise probabilities and boundaries, against a tree written out
//! path by path here: no recombination, no rollback and no lattice type.

use crate::common::{d, valuation};
use std::sync::Arc;

use helixrs::{
    AnyInstrument, BermudanPortfolio, BermudanSwaption, CallableBy, CallableSwap, CollateralSpec,
    Currency, Curve, DayCountFraction, MarketContext, PricingError, Records, Side,
    SwaptionUnderlying, swap_builder_on_index,
};
use jiff::civil::Date;

const A: f64 = 0.03;
const SIGMA: f64 = 0.009;
const ZERO: f64 = 0.03;

fn market(sigma: f64) -> MarketContext {
    let curve = Curve::flat(valuation(), ZERO, DayCountFraction::Act365Fixed).expect("flat");
    let curve = Arc::new(curve);
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(Currency::USD), curve.clone())
        .with_projection("USD-SOFR", curve)
        .with_hull_white(Currency::USD, A, sigma)
}

fn underlying(rate: f64, side: Side) -> SwaptionUnderlying {
    let AnyInstrument::Ois(swap) = swap_builder_on_index(d(2027, 1, 4), d(2032, 1, 4), "USD-SOFR")
        .expect("a registered index")
        .with_notional(1_000_000.0)
        .with_fixed_rate(rate)
        .with_side(side)
        .build()
        .expect("well specified")
    else {
        panic!("an OIS")
    };
    SwaptionUnderlying::Ois(swap)
}

fn option(dates: &[Date], strike: f64, kind: Side) -> BermudanSwaption {
    BermudanSwaption::new(underlying(strike, kind), dates.to_vec(), strike, kind).expect("booked")
}

fn exercises() -> Vec<Date> {
    vec![d(2028, 1, 4), d(2029, 1, 4), d(2030, 1, 4)]
}

fn numbers<'a>(table: &'a Records, column: &str) -> &'a [f64] {
    table[column].numbers().expect("a number column")
}

fn texts<'a>(table: &'a Records, column: &str) -> &'a [String] {
    table[column].text().expect("a text column")
}

/// Mass is nonnegative, splits date by date and sums to one.
fn assert_conserved(table: &Records) {
    let (first, never) = (
        numbers(table, "first_exercise_probability"),
        numbers(table, "never_exercised_probability"),
    );
    let (before, after) = (
        numbers(table, "surviving_before"),
        numbers(table, "surviving_after"),
    );
    assert!(first.iter().chain(after).all(|p| *p >= 0.0));
    assert!((first.iter().sum::<f64>() + never[0] - 1.0).abs() < 1e-10);
    for i in 0..table.len() {
        assert!((before[i] - first[i] - after[i]).abs() < 1e-12);
        if i > 0 {
            assert!((before[i] - after[i - 1]).abs() < 1e-12);
        }
    }
}

// --- the independent tree -----------------------------------------------------

fn years(date: Date) -> f64 {
    DayCountFraction::Act365Fixed.year_fraction(valuation(), date)
}
fn df(date: Date) -> f64 {
    (-ZERO * years(date)).exp()
}
/// Variance of the mean-reverting state over `dt`.
fn variance(dt: f64) -> f64 {
    SIGMA * SIGMA * (1.0 - (-2.0 * A * dt).exp()) / (2.0 * A)
}
/// Risk-neutral mean of the short rate above the forward.
fn convexity(t: f64) -> f64 {
    SIGMA * SIGMA / (2.0 * A * A) * (1.0 - (-A * t).exp()).powi(2)
}

/// The swap entered on `date`, per unit notional: `(date, amount)` payments,
/// signed to the option holder.
fn entered(option: &BermudanSwaption, date: Date) -> Vec<(Date, f64)> {
    let fixed: Vec<_> = option
        .underlying
        .fixed_periods()
        .into_iter()
        .filter(|(start, _, _)| *start >= date)
        .collect();
    let (start, last) = (fixed[0].0, fixed[fixed.len() - 1].1);
    let annuity: f64 = fixed.iter().map(|(_, pay, tau)| df(*pay) * tau).sum();
    // Compounded overnight coupons telescope to a ratio of discount factors.
    let floating: f64 = option
        .underlying
        .floating()
        .coupons()
        .iter()
        .filter(|c| c.accrual_start().is_some_and(|s| s >= start))
        .map(|c| {
            let (from, to) = (c.accrual_start().unwrap(), c.accrual_end().unwrap());
            (df(from) / df(to) - 1.0) * df(c.payment_date())
        })
        .sum();
    let basis = (df(start) - df(last) - floating) / annuity;
    let sign = if option.is_payer() { 1.0 } else { -1.0 };
    let mut flows = vec![(start, sign), (last, -sign)];
    flows.extend(
        fixed
            .iter()
            .map(|(_, pay, tau)| (*pay, -sign * (option.strike + basis) * tau)),
    );
    flows
}

/// Value on `date` of `flows` at state `x`, by the affine bond formula.
fn value_at(flows: &[(Date, f64)], date: Date, x: f64) -> f64 {
    let t = years(date);
    flows
        .iter()
        .map(|(pay, amount)| {
            let b = (1.0 - (-A * (years(*pay) - t)).exp()) / A;
            let exponent = -b * (x + convexity(t)) - 0.5 * variance(t) * b * b;
            amount * df(*pay) / df(date) * exponent.exp()
        })
        .sum()
}

/// A tree with one step per event date.
struct Tree {
    dates: Vec<Date>,
    dx: Vec<f64>,
    alpha: Vec<f64>,
    flows: Vec<Option<Vec<(Date, f64)>>>,
}

struct Path {
    level: i64,
    probability: f64,
    discount: f64,
}

impl Tree {
    fn new(option: &BermudanSwaption) -> Self {
        let last = *option.exercise_dates.last().unwrap();
        let mut dates = option.exercise_dates.clone();
        let payments = option.underlying.fixed_periods();
        dates.extend(payments.into_iter().map(|p| p.1).filter(|p| *p < last));
        dates.retain(|x| *x > valuation());
        dates.push(valuation());
        dates.sort_unstable();
        dates.dedup();
        let mut dx = vec![0.0];
        dx.extend(
            dates
                .windows(2)
                .map(|w| (3.0 * variance(years(w[1]) - years(w[0]))).sqrt()),
        );
        let flows = dates
            .iter()
            .map(|x| {
                (*x > valuation() && option.exercise_dates.contains(x)).then(|| entered(option, *x))
            })
            .collect();
        let mut tree = Self {
            dates,
            dx,
            alpha: Vec::new(),
            flows,
        };
        // Fit each step's rate to the curve over every path so far.
        let mut paths = vec![Path {
            level: 0,
            probability: 1.0,
            discount: 1.0,
        }];
        for i in 0..tree.steps() {
            let dt = tree.dt(i);
            let span: f64 = paths
                .iter()
                .map(|p| p.probability * p.discount * (-tree.x(i, p.level) * dt).exp())
                .sum();
            tree.alpha.push((span / df(tree.dates[i + 1])).ln() / dt);
            paths = paths.iter().flat_map(|p| tree.extend(i, p)).collect();
        }
        tree
    }

    fn steps(&self) -> usize {
        self.dates.len() - 1
    }
    fn dt(&self, i: usize) -> f64 {
        years(self.dates[i + 1]) - years(self.dates[i])
    }
    #[allow(clippy::cast_precision_loss)] // Levels are at most the step count.
    fn x(&self, i: usize, level: i64) -> f64 {
        level as f64 * self.dx[i]
    }

    /// The three continuations of a path.
    #[allow(clippy::cast_possible_truncation)] // As above.
    fn extend(&self, i: usize, path: &Path) -> [Path; 3] {
        let dt = self.dt(i);
        let mean = self.x(i, path.level) * (-A * dt).exp() / self.dx[i + 1];
        let centre = mean.round();
        let u = mean - centre;
        let discount = path.discount * (-(self.alpha[i] + self.x(i, path.level)) * dt).exp();
        [
            (1, (1.0 + 3.0 * u * u + 3.0 * u) / 6.0),
            (0, (4.0 - 6.0 * u * u) / 6.0),
            (-1, (1.0 + 3.0 * u * u - 3.0 * u) / 6.0),
        ]
        .map(|(up, p)| Path {
            level: centre as i64 + up,
            probability: path.probability * p,
            discount,
        })
    }

    /// `(option value, exercised)` on arrival at a node.
    fn decide(&self, i: usize, level: i64) -> (f64, bool) {
        let hold = if i == self.steps() {
            0.0
        } else {
            let here = Path {
                level,
                probability: 1.0,
                discount: 1.0,
            };
            self.extend(i, &here)
                .iter()
                .map(|p| p.probability * p.discount * self.decide(i + 1, p.level).0)
                .sum()
        };
        match &self.flows[i] {
            Some(flows) => {
                let exercise = value_at(flows, self.dates[i], self.x(i, level));
                (exercise.max(hold), exercise > hold)
            }
            None => (hold, false),
        }
    }

    /// `(date, first-exercise probability, digital value)` and the mass left.
    fn first_exercise(&self) -> (Vec<(Date, f64, f64)>, f64) {
        let mut paths = vec![Path {
            level: 0,
            probability: 1.0,
            discount: 1.0,
        }];
        let mut out = Vec::new();
        for i in 0..=self.steps() {
            if self.flows[i].is_some() {
                let (gone, left): (Vec<_>, Vec<_>) =
                    paths.into_iter().partition(|p| self.decide(i, p.level).1);
                out.push((
                    self.dates[i],
                    gone.iter().map(|p| p.probability).sum(),
                    gone.iter().map(|p| p.probability * p.discount).sum(),
                ));
                paths = left;
            }
            if i < self.steps() {
                paths = paths.iter().flat_map(|p| self.extend(i, p)).collect();
            }
        }
        (out, paths.iter().map(|p| p.probability).sum())
    }
}

#[test]
fn every_path_enumerated_gives_the_same_masses() {
    let m = market(SIGMA);
    let one = vec![d(2028, 1, 4)];
    let mut with_expired = vec![d(2025, 1, 6), valuation()];
    with_expired.extend(exercises());
    for dates in [one, exercises(), with_expired] {
        for kind in [Side::Payer, Side::Receiver] {
            for strike in [0.025, 0.0304, 0.036] {
                let booked = option(&dates, strike, kind);
                let tree = Tree::new(&booked);
                let steps = u32::try_from(tree.steps()).unwrap();
                // The two trees are one model before their masses are compared.
                let price = BermudanPortfolio::new(&m, &[&booked], Some(steps)).unwrap();
                let value = price.npv(0).unwrap() / 1e6;
                assert!((value - tree.decide(0, 0).0).abs() < 1e-11);
                let table = AnyInstrument::from(booked)
                    .exercise_probabilities(&m, Some(steps))
                    .unwrap();
                assert_conserved(&table);
                let (want, never) = tree.first_exercise();
                let expired = dates.len() - want.len();
                assert_eq!(table.len(), dates.len());
                let first = numbers(&table, "first_exercise_probability");
                let given = numbers(&table, "conditional_probability");
                let digital = numbers(&table, "digital_value");
                for i in 0..expired {
                    assert_eq!(texts(&table, "status")[i], "expired");
                    assert!(first[i].abs() < 1e-300 && given[i].is_nan());
                }
                let mut alive = 1.0;
                for (i, (_, p, pv)) in want.iter().enumerate() {
                    let i = i + expired;
                    assert_eq!(texts(&table, "status")[i], "live");
                    assert!((first[i] - p).abs() < 1e-12, "{} vs {p}", first[i]);
                    assert!((digital[i] - pv).abs() < 1e-12);
                    assert!((given[i] - p / alive).abs() < 1e-11);
                    alive -= p;
                }
                let got = numbers(&table, "never_exercised_probability")[0];
                assert!((got - never).abs() < 1e-12, "{got} vs {never}");
            }
        }
    }
}

/// Every node enters a deep payer at once, so later dates have nothing left.
/// The volatility keeps the lattice's lowest rate above the strike.
#[test]
fn no_remaining_mass_has_no_conditional_rate() {
    let table = AnyInstrument::from(option(&exercises(), -0.05, Side::Payer))
        .exercise_probabilities(&market(1e-4), None)
        .unwrap();
    assert_conserved(&table);
    let first = numbers(&table, "first_exercise_probability");
    let given = numbers(&table, "conditional_probability");
    assert!((first[0] - 1.0).abs() < 1e-12 && (given[0] - 1.0).abs() < 1e-12);
    assert!(given[1..].iter().all(|p| p.is_nan()));
    assert!(numbers(&table, "surviving_after").iter().all(|p| *p == 0.0));
}

#[test]
fn a_wholly_expired_right_is_never_exercised() {
    let m = market(SIGMA);
    let booked = AnyInstrument::from(option(&[valuation()], 0.03, Side::Payer));
    let table = booked.exercise_probabilities(&m, None).unwrap();
    assert_conserved(&table);
    assert_eq!(texts(&table, "status"), ["expired"]);
    assert!((numbers(&table, "never_exercised_probability")[0] - 1.0).abs() < 1e-15);
    let edges = booked.exercise_boundaries(&m, None).unwrap();
    assert_eq!(texts(&edges, "region"), [""]);
    assert!(numbers(&edges, "lower_rate")[0].is_nan());
}

/// One date has a closed form: the state is normal and exercise is one-sided.
#[test]
fn refinement_approaches_the_normal_law() {
    let m = market(SIGMA);
    let date = d(2028, 1, 4);
    let booked = option(&[date], 0.0304, Side::Payer);
    let flows = entered(&booked, date);
    let (mut low, mut high) = (-0.1, 0.1);
    for _ in 0..80 {
        let mid = f64::midpoint(low, high);
        if value_at(&flows, date, mid) > 0.0 {
            high = mid;
        } else {
            low = mid;
        }
    }
    let t = years(date);
    let probability = helixrs::models::credit::norm_cdf(-low / variance(t).sqrt());
    let critical = ZERO + convexity(t) + low;
    let booked = AnyInstrument::from(booked);
    for steps in [50, 100, 200, 400, 700] {
        let table = booked.exercise_probabilities(&m, Some(steps)).unwrap();
        let edges = booked.exercise_boundaries(&m, Some(steps)).unwrap();
        let step = numbers(&edges, "rate_step")[0];
        // A node carries its whole cell, so the mass is right to one cell's.
        let cell = step / (variance(t) * std::f64::consts::TAU).sqrt();
        let got = numbers(&table, "first_exercise_probability")[0];
        assert!((got - probability).abs() < cell, "{steps}: {got}");
        assert_eq!(texts(&edges, "region"), ["above"]);
        let lower = numbers(&edges, "lower_rate")[0];
        assert!(lower >= critical - 1e-9 && lower - critical <= step + 1e-9);
        assert!(numbers(&edges, "upper_rate")[0].is_nan());
    }
}

#[test]
fn refinement_is_stable_with_several_dates() {
    let m = market(SIGMA);
    let booked = AnyInstrument::from(option(&exercises(), 0.0304, Side::Payer));
    let at = |steps| {
        let table = booked.exercise_probabilities(&m, Some(steps)).unwrap();
        assert_conserved(&table);
        numbers(&table, "first_exercise_probability").to_vec()
    };
    let fine = at(1200);
    for steps in [150, 300, 600] {
        // One node's mass on a slice falls as the root of the step count.
        let bound = 0.6 / f64::from(steps).sqrt();
        for (a, b) in at(steps).iter().zip(&fine) {
            assert!((a - b).abs() < bound, "{steps}: {a} vs {b}");
        }
    }
}

#[test]
fn a_callable_swap_reports_the_side_that_cancels() {
    let m = market(SIGMA);
    for (by, code, kind, region) in [
        (CallableBy::Holder, "holder", Side::Receiver, "below"),
        (
            CallableBy::Counterparty,
            "counterparty",
            Side::Payer,
            "above",
        ),
    ] {
        let swap = CallableSwap::new(underlying(0.0304, Side::Payer), exercises(), by).unwrap();
        let swap = AnyInstrument::from(swap);
        let right = AnyInstrument::from(option(&exercises(), 0.0304, kind));
        let table = swap.exercise_probabilities(&m, None).unwrap();
        let alone = right.exercise_probabilities(&m, None).unwrap();
        assert_eq!(texts(&table, "exercised_by"), [code; 3]);
        assert_eq!(texts(&alone, "exercised_by"), ["holder"; 3]);
        assert_eq!(texts(&table, "measure"), ["risk_neutral"; 3]);
        for column in ["first_exercise_probability", "digital_value"] {
            assert_eq!(numbers(&table, column), numbers(&alone, column));
        }
        let edges = swap.exercise_boundaries(&m, None).unwrap();
        assert_eq!(texts(&edges, "region"), [region; 3]);
    }
}

#[test]
fn boundaries_name_all_and_none_without_a_rate() {
    let m = market(SIGMA);
    for (strike, region) in [(-0.2, "all"), (0.5, "none")] {
        let edges = AnyInstrument::from(option(&[d(2028, 1, 4)], strike, Side::Payer))
            .exercise_boundaries(&m, None)
            .unwrap();
        assert_eq!(texts(&edges, "region"), [region]);
        assert!(numbers(&edges, "lower_rate")[0].is_nan());
        assert!(numbers(&edges, "upper_rate")[0].is_nan());
    }
    // Without volatility there is one node, and still a whole answer.
    let table = AnyInstrument::from(option(&exercises(), 0.02, Side::Payer))
        .exercise_probabilities(&market(0.0), None)
        .unwrap();
    assert_conserved(&table);
}

#[test]
fn diagnostics_leave_value_and_risk_alone() {
    let m = market(SIGMA);
    let trade = option(&exercises(), 0.0304, Side::Payer);
    let booked = AnyInstrument::from(trade.clone());
    let lift = m.lift::<f64>();
    let ones = vec![1.0; m.view(&lift).unwrap().input_ids().len()];
    let read = || {
        let risk = trade.cross_risk(&m, &ones, &ones).unwrap();
        (booked.npv(&m).unwrap().to_bits(), risk.map(f64::to_bits))
    };
    let before = read();
    booked.exercise_probabilities(&m, None).unwrap();
    booked.exercise_boundaries(&m, Some(200)).unwrap();
    assert_eq!(read(), before);
}

#[test]
fn other_products_and_impossible_grids_are_refused() {
    let m = market(SIGMA);
    let swap = underlying(0.03, Side::Payer).as_instrument();
    assert!(matches!(
        swap.exercise_probabilities(&m, None),
        Err(PricingError::UnsupportedForProduct {
            entry_point: "exercise_probabilities",
            ..
        })
    ));
    let booked = AnyInstrument::from(option(&exercises(), 0.03, Side::Payer));
    assert!(booked.exercise_boundaries(&m, Some(1)).is_err());
}
