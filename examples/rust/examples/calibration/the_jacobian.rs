//! The Jacobian of a calibration: how each pillar moves with each quote — the
//! Rust twin of `examples/python/calibration/the_jacobian.py`, step for step on
//! the same verbs.
//!
//! What it is: a solved curve's pillars are functions of the quotes it was
//! solved from. The Jacobian holds their derivatives: row i is pillar i's log
//! discount factor, column j is quote j. It is what turns risk to the curve (how
//! a trade moves when one pillar's zero rate moves) into risk to the quotes the
//! desk can actually trade and hedge with (how it moves when one par swap rate
//! moves). Desks call this mapping "zero to par".
//!
//! Convention: USD SOFR OIS, one curve that discounts USD and projects SOFR,
//! log-linear in the discount factor. Zero rates are continuously compounded on
//! Act/365F from the close. A bucketed pillar risk (`DV01_LADDER`) is the value
//! change for a one basis point rise in that pillar's zero rate, split by the
//! role the curve plays (discount, projection); a par ladder (`PAR_LADDER`) is
//! the value change for a one basis point rise in one quote, the curve re-solved.
//!
//! What it shows:
//! 1. one row per pillar and one column per quote;
//! 2. the bootstrap's shape: lower triangular, negative on the diagonal;
//! 3. a column is what re-solving after a small bump of its quote moves;
//! 4. zero risk mapped through the Jacobian is the par ladder, exactly;
//! 5. the par ladder agrees with bumping the quote and re-marking.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The 7Y receiver's terms are made up for illustration.
//!
//! Run:  cargo run -p helixio-examples --example calibration-the_jacobian

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE};
use helixrs::Result;
use helixrs::trading::presets::{DV01_LADDER, PAR_LADDER};
use helixrs::{
    AnyInstrument, Book, Calibrated, DayCountFraction, MarketContext, Period, Termination,
    YieldCurve, calibrate_on, par_calibration_instruments, report_records, template,
};
use jiff::civil::Date;

/// The SOFR quotes as `(tenor, quote)`, in sheet order.
fn sheet() -> Vec<(&'static str, f64)> {
    USD_SOFR_CLOSE
        .iter()
        .map(|(_, tenor, q)| (*tenor, *q))
        .collect()
}

/// The SOFR curve solved from `quotes`, and the market it is filed in.
fn solve(quotes: &[(&str, f64)]) -> Result<(Calibrated, MarketContext)> {
    let close = MARKET_DATE;
    let tenors = quotes
        .iter()
        .map(|(t, _)| t.parse::<Period>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let rates: Vec<f64> = quotes.iter().map(|(_, q)| *q).collect();
    let calibration_instruments =
        par_calibration_instruments("USD-SOFR-OIS", close, &tenors, &rates, 1.0)?;
    let solved = calibrate_on(
        &helixrs::MarketContext::new(close),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )?;
    // Filed through the helpers, the one curve sits under both its roles and
    // keeps the ladder it was solved from, so risk can be read per quote.
    let market = MarketContext::new(close).with_curve_helpers(&calibration_instruments)?;
    Ok((solved, market))
}

/// The same quotes with `tenor` raised by `by`.
fn bumped(tenor: &str, by: f64) -> Vec<(&'static str, f64)> {
    sheet()
        .into_iter()
        .map(|(t, q)| (t, if t == tenor { q + by } else { q }))
        .collect()
}

/// `ln D(day)` on the USD discount curve `market` holds.
fn log_discount(market: &MarketContext, day: Date) -> Result<f64> {
    let (curve, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    Ok(curve.view::<f64>().discount(day)?.ln())
}

/// What step 1 hands the rest: the Jacobian, the market, the trade, its
/// report and which rows of it are the par ladder.
type Position = (
    Vec<Vec<f64>>,
    MarketContext,
    AnyInstrument,
    Ladder,
    Vec<usize>,
);

/// The report the steps read: the measure, label, date and value of each row.
struct Ladder {
    measures: Vec<String>,
    labels: Vec<String>,
    dates: Vec<Date>,
    values: Vec<f64>,
}

// --- 1. Rows are pillars, columns are quotes -----------------------------------
// Twelve quotes solve twelve pillars, so the matrix is square. The trade whose
// risk we map is a made-up 7Y receiver of 50mm at 3.90%, the desk's position.
fn rows_and_columns() -> Result<Position> {
    let (solved, market) = solve(&sheet())?;
    let jacobian = solved
        .provenance
        .ladder()
        .expect("a solved curve carries its ladder")
        .jacobian()
        .to_vec();
    let size = jacobian.len();
    println!(
        "Jacobian: {size} rows (pillars) x {} columns (quotes)",
        jacobian[0].len()
    );
    assert!(size == USD_SOFR_CLOSE.len() && jacobian.iter().all(|row| row.len() == size));
    let receiver = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("7Y".parse::<Termination>()?)?
        .with_notional(50e6)
        .with_fixed_rate(0.0390)
        .build()?;
    let book = Book::new()
        .add("SOFR-7Y-RCV", receiver.clone(), 1.0)
        .attach_market(market.clone());
    let rows = report_records(&book.report(&[DV01_LADDER, PAR_LADDER], MARKET_DATE)?);
    let ladder = Ladder {
        measures: rows["measure"].text().expect("text").to_vec(),
        labels: rows["label"].text().expect("text").to_vec(),
        dates: rows["date"]
            .dates()
            .expect("dates")
            .iter()
            .map(|d| d.expect("a dated row"))
            .collect(),
        values: rows["value"].numbers().expect("numbers").to_vec(),
    };
    let par: Vec<usize> = (0..ladder.measures.len())
        .filter(|&i| ladder.measures[i] == "PAR_LADDER")
        .collect();
    // The par ladder dates each row at the pillar its quote solves.
    let labels: Vec<&str> = par.iter().map(|&i| ladder.labels[i].as_str()).collect();
    assert_eq!(labels, sheet().iter().map(|(t, _)| *t).collect::<Vec<_>>());
    Ok((jacobian, market, receiver, ladder, par))
}

// --- 2. The shape of a bootstrap -----------------------------------------------
// A pillar depends only on its own quote and the ones before it (the 2Y swap
// never reads past two years), so nothing sits above the diagonal. A higher par
// rate means a lower discount factor at its own pillar, so the diagonal is
// negative. Below the diagonal the entries are small and of either sign: raising
// an earlier quote lowers the early factors, and a later pillar compensates.
fn shape(jacobian: &[Vec<f64>]) {
    let size = jacobian.len();
    let above: usize = (0..size)
        .map(|i| (i + 1..size).filter(|&j| jacobian[i][j] != 0.0).count())
        .sum();
    let negative = (0..size).filter(|&i| jacobian[i][i] < 0.0).count();
    println!(
        "entries above the diagonal: {above}; negative diagonal entries: {negative} of {size}"
    );
    assert_eq!(above, 0, "lower triangular");
    assert_eq!(negative, size, "a higher quote lowers its own pillar");
}

// --- 3. A column is a bump ------------------------------------------------------
// Raise the 5Y quote by a hundredth of a basis point and solve again. Every
// pillar's log discount factor moves by its entry in the 5Y column times the
// bump, to first order; the pillars before 5Y do not move at all.
fn a_column_is_a_bump(
    jacobian: &[Vec<f64>],
    market: &MarketContext,
    pillars: &[Date],
) -> Result<()> {
    let five = sheet()
        .iter()
        .position(|(t, _)| *t == "5Y")
        .expect("5Y quoted");
    let step = 1e-6;
    let (_, up) = solve(&bumped("5Y", step))?;
    for (i, &pillar) in pillars.iter().enumerate() {
        let moved = (log_discount(&up, pillar)? - log_discount(market, pillar)?) / step;
        if i == five {
            println!(
                "d ln D(5Y) / d q(5Y): Jacobian {:.6}, re-solved {moved:.6}",
                jacobian[i][five]
            );
        }
        assert!(
            (moved - jacobian[i][five]).abs() < 1e-4,
            "column 5Y at pillar {pillar}"
        );
        if i < five {
            assert_eq!(moved, 0.0, "a bump never moves an earlier pillar");
        }
    }
    Ok(())
}

// --- 4. From zero risk to par risk ---------------------------------------------
// The pillar risk is per basis point of a pillar's zero rate z_i, and
// ln D_i = -z_i t_i, so a quote bump dq moves z_i by -J[i][j] dq / t_i. Sum
// that over the pillars (both roles: the curve discounts and projects) and the
// zero ladder becomes the par ladder. This is the chain rule the risk engine
// runs; done by hand it agrees to round-off.
fn zero_to_par(jacobian: &[Vec<f64>], ladder: &Ladder, par: &[usize], pillars: &[Date]) {
    let zero: Vec<f64> = pillars
        .iter()
        .map(|p| {
            (0..ladder.measures.len())
                .filter(|&i| ladder.measures[i] == "DV01_LADDER" && ladder.dates[i] == *p)
                .map(|i| ladder.values[i])
                .sum()
        })
        .collect();
    let years: Vec<f64> = pillars
        .iter()
        .map(|p| DayCountFraction::Act365Fixed.year_fraction(MARKET_DATE, *p))
        .collect();
    for (j, &i_par) in par.iter().enumerate() {
        let mapped: f64 = (0..pillars.len())
            .map(|i| zero[i] * -jacobian[i][j] / years[i])
            .sum();
        let row = ladder.values[i_par];
        assert!(
            (mapped - row).abs() <= 1e-9 * row.abs().max(1.0),
            "{} maps to its ladder row",
            ladder.labels[i_par]
        );
        println!(
            "{:>4}  par ladder {row:12.2}  zero risk through the Jacobian {mapped:12.2}",
            ladder.labels[i_par]
        );
    }
}

// --- 5. The ladder is a re-mark ----------------------------------------------------
// What the ladder promises: raise the 7Y quote one basis point, re-solve the
// curve, revalue. The receiver loses about its 7Y row; the rest is convexity.
fn a_re_mark(
    receiver: &AnyInstrument,
    market: &MarketContext,
    ladder: &Ladder,
    par: &[usize],
) -> Result<()> {
    let seven = sheet()
        .iter()
        .position(|(t, _)| *t == "7Y")
        .expect("7Y quoted");
    let (_, up) = solve(&bumped("7Y", 1e-4))?;
    let pnl = receiver.npv(&up)? - receiver.npv(market)?;
    let row = ladder.values[par[seven]];
    println!("7Y quote +1bp: P&L {pnl:.2} against the 7Y ladder row {row:.2}");
    assert!(
        pnl < 0.0,
        "a receiver loses when its own tenor's quote rises"
    );
    assert!(
        (pnl - row).abs() <= 0.01 * row.abs(),
        "first order within convexity"
    );
    Ok(())
}

fn main() -> Result<()> {
    let (jacobian, market, receiver, ladder, par) = rows_and_columns()?;
    let pillars: Vec<Date> = par.iter().map(|&i| ladder.dates[i]).collect();
    shape(&jacobian);
    a_column_is_a_bump(&jacobian, &market, &pillars)?;
    zero_to_par(&jacobian, &ladder, &par, &pillars);
    a_re_mark(&receiver, &market, &ladder, &par)
}
