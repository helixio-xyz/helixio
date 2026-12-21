//! Two curves that are not interpolated through quotes: a parametric curve
//! fitted to a bond universe, and a step curve that moves on policy dates, in
//! six steps — the Rust twin of
//! `examples/python/curves/parametric_and_step_curves.py`, step for step on the
//! same verbs.
//!
//! What it is: a government-bond desk smooths its universe with a Nelson-Siegel
//! curve (and its six-number Svensson cousin) to see which bonds look rich or
//! cheap; a short-end desk writes the overnight rate it expects as a step path,
//! flat between central-bank decisions and lifted over the year-end turn.
//!
//! Convention: the bonds are Treasury-style bullets, semiannual coupons on
//! ACT/ACT ICMA, quoted clean per 100 face. Nelson-Siegel writes the zero rate
//! at t as level + slope * L(x) + hump * (L(x) - exp(-x)), with x = t / scale
//! and L(x) = (1 - exp(-x)) / x. A step curve holds one instantaneous forward
//! between consecutive knots; each knot is tagged with what happens there: a
//! policy decision taking effect (`meeting:FED`), a turn of the year (`turn`),
//! or nothing named (`anon`).
//!
//! What it shows:
//!  1. a fit is a handful of numbers, not one pillar per bond;
//!  2. the fitted zero rate is the Nelson-Siegel formula at those numbers;
//!  3. a smoother leaves each bond a misfit, which is the desk's rich/cheap signal;
//!  4. Svensson adds a second hump and nests Nelson-Siegel;
//!  5. a step curve compounds a policy path, and its forward between knots is the path;
//!  6. inside a window the forward does not move, and the knots keep their tags.
//!
//! Market: built here, made-up data for illustration, not a market record: the
//! bond universe and the policy path. The close date is the shared `MARKET_DATE`.
//!
//! Python's `curves.DiscountCurve.step_forward` is Rust's `StepForward`, and
//! Python's `knot_tags()` reads what Rust's `knot_kinds()` spells with `KnotKind::tag`.
//!
//! Run:  cargo run -p helixio-examples --example curves-parametric_and_step_curves

use helixio_examples::MARKET_DATE;
use helixrs::Result;
use helixrs::{
    BondFitRow, Currency, Curve, DayCountFraction, FitWeights, FittedForm, FixedRateBond,
    Frequency, KnotKind, StepForward, YieldCurve, fit_bond_curve,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: eight Treasury-style
// bullets as (issue, maturity, coupon, clean price).
const UNIVERSE: [(Date, Date, f64, f64); 8] = [
    (date(2025, 11, 30), date(2027, 11, 30), 0.03625, 99.55),
    (date(2025, 10, 31), date(2028, 10, 31), 0.03500, 99.05),
    (date(2026, 1, 31), date(2030, 1, 31), 0.03875, 100.20),
    (date(2025, 12, 31), date(2031, 12, 31), 0.03750, 99.30),
    (date(2026, 2, 15), date(2034, 2, 15), 0.04000, 99.85),
    (date(2026, 8, 15), date(2036, 8, 15), 0.04125, 99.40),
    (date(2025, 11, 15), date(2045, 11, 15), 0.04625, 101.10),
    (date(2026, 8, 15), date(2056, 8, 15), 0.04500, 97.80),
];

// Made-up data for illustration, not a market record: the overnight path the
// desk expects, as (knot date, what happens there, rate up to that knot). Held
// to the 9 December decision (effective the 10th), cut, a premium over the
// year end, held again to the late-January decision, then lower.
const PATH: [(Date, &str, f64); 5] = [
    (date(2026, 12, 10), "meeting:FED", 0.0388),
    (date(2026, 12, 31), "turn", 0.0364),
    (date(2027, 1, 4), "anon", 0.0415),
    (date(2027, 1, 28), "meeting:FED", 0.0364),
    (date(2027, 11, 1), "anon", 0.0341),
];

/// Nelson-Siegel's four numbers: level, slope, hump, scale.
type NelsonSiegelParams = (f64, f64, f64, f64);

/// Calendar days from `start` to `end`.
fn days(start: Date, end: Date) -> f64 {
    f64::from((end - start).get_days())
}

/// ACT/365F from the close: the clock both curves read rates on.
fn years(d: Date) -> f64 {
    days(MARKET_DATE, d) / 365.0
}

/// The universe as `(bond, clean price)` quotes.
fn quotes() -> Result<Vec<(FixedRateBond, f64)>> {
    let mut quotes = Vec::new();
    for (issue, maturity, coupon, price) in UNIVERSE {
        let bond = FixedRateBond::bullet(
            Currency::USD,
            issue,
            maturity,
            coupon,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
        )?;
        quotes.push((bond, price));
    }
    Ok(quotes)
}

// --- 1. Fit a Nelson-Siegel curve to the universe ------------------------------
// Eight prices, four parameters: a long-run level, a slope (short minus long),
// a hump in the belly and the maturity scale the slope and hump decay over.
// The fit weights each bond by the inverse of its duration, so a price error
// counts as the yield error it implies rather than in raw points.
fn fit(quotes: &[(FixedRateBond, f64)]) -> Result<(Curve, Vec<BondFitRow>, NelsonSiegelParams)> {
    let fitted = fit_bond_curve(
        MARKET_DATE,
        quotes,
        FittedForm::NelsonSiegel,
        FitWeights::InverseDuration,
    )?;
    let Curve::NelsonSiegel(form) = &fitted.curve else {
        unreachable!("a Nelson-Siegel fit")
    };
    let (level, slope, hump, scale) = form.natural();
    println!(
        "Nelson-Siegel: {} parameters for {} bonds",
        fitted.curve.parameter_count(),
        quotes.len()
    );
    println!(
        "  level {:.6}%  slope {:+.6}%  hump {:+.6}%  scale {scale:.4}y",
        level * 100.0,
        slope * 100.0,
        hump * 100.0
    );
    assert_eq!(fitted.curve.parameter_count(), 4);
    Ok((fitted.curve, fitted.rows, (level, slope, hump, scale)))
}

// --- 2. The curve is the formula -----------------------------------------------
// A parametric curve has no pillars to read between: its zero rate at any date
// is the formula at the fitted numbers. Far out, both loadings decay like
// scale / t, so the zero rate tends to the level, which is why the level reads
// as the market's long-run rate.
fn formula(curve: &Curve, (level, slope, hump, scale): NelsonSiegelParams) -> Result<()> {
    let view = curve.view::<f64>();
    let ten = date(2036, 11, 3);
    let x = years(ten) / scale;
    let loading = (1.0 - (-x).exp()) / x;
    let by_formula = level + slope * loading + hump * (loading - (-x).exp());
    println!(
        "10Y zero  curve {:.10}  formula {by_formula:.10}",
        view.zero_rate(ten)?
    );
    assert!((view.zero_rate(ten)? - by_formula).abs() < 1e-14);
    let far = date(2126, 11, 2);
    assert!(
        (view.zero_rate(far)? - level).abs()
            <= (slope.abs() + hump.abs()) * scale / years(far) + 1e-15
    );
    Ok(())
}

// --- 3. The misfit is the signal -----------------------------------------------
// Four numbers cannot reprice eight bonds, and are not meant to: the curve is
// the universe's fair shape, and each bond's distance from it is the desk's
// relative-value read. The misfit is model yield less market yield: positive
// means the curve yields more than the bond does, so the bond's price sits
// above the curve's (rich); negative, below it (cheap). Price falls as yield
// rises, so the sign of the yield misfit and of the price gap agree.
fn misfit(rows: &[BondFitRow]) {
    for row in rows {
        let side = if row.yield_misfit > 0.0 {
            "rich"
        } else {
            "cheap"
        };
        println!(
            "  {}  market {:7.3}  model {:7.3}  misfit {:+6.2}bp  {side}",
            row.maturity,
            row.market_clean,
            row.model_clean,
            row.yield_misfit * 1e4
        );
    }
    let maturities: Vec<Date> = UNIVERSE.iter().map(|(_, m, _, _)| *m).collect();
    assert_eq!(
        rows.iter().map(|r| r.maturity).collect::<Vec<_>>(),
        maturities
    );
    assert!(
        rows.iter().any(|r| r.yield_misfit.abs() > 1e-6),
        "a smoother does not reprice every bond"
    );
    for row in rows.iter().filter(|r| r.yield_misfit.abs() > 1e-9) {
        assert_eq!(
            row.yield_misfit > 0.0,
            row.market_clean > row.model_clean,
            "price falls as yield rises"
        );
    }
}

// --- 4. Svensson: a second hump -------------------------------------------------
// Svensson adds a second hump with its own scale, six numbers in all, and with
// the second hump at zero it is Nelson-Siegel again. Desks reach for it when
// the long end bends the other way from the belly. Six numbers on eight bonds
// leave the duration-weighted solve nearly undetermined here, so this fit
// weights every bond equally: the weighting is a choice that changes the answer,
// and a desk states it beside the curve.
fn svensson(quotes: &[(FixedRateBond, f64)], ns_rows: &[BondFitRow]) -> Result<()> {
    let fitted = fit_bond_curve(MARKET_DATE, quotes, FittedForm::Svensson, FitWeights::Equal)?;
    let Curve::Svensson(form) = &fitted.curve else {
        unreachable!("a Svensson fit")
    };
    let params = form.natural();
    let rms = |fit: &[BondFitRow]| {
        (fit.iter().map(|r| r.yield_misfit.powi(2)).sum::<f64>()
            / f64::from(u32::try_from(fit.len()).expect("a few bonds")))
        .sqrt()
            * 1e4
    };
    // The misfits come out of an iterative fit, so they are printed to the
    // precision its tolerance supports, not to the last bit of a float.
    println!(
        "Svensson: {} parameters, level {:.6}%; rms misfit nelson_siegel {:.4}bp svensson {:.4}bp",
        fitted.curve.parameter_count(),
        params.0 * 100.0,
        rms(ns_rows),
        rms(&fitted.rows)
    );
    assert_eq!(fitted.curve.parameter_count(), 6);
    Ok(())
}

// --- 5. A step curve from a policy path ----------------------------------------
// Compound the path window by window into discount factors, one per knot, and
// build a step curve on them. The forward between two knots is then exactly
// the path's rate for that window: the curve is the desk's policy view, stated
// as a discount curve any pricer can read. The turn window carries a premium
// because balance sheets are scarce over the year end.
fn step_curve() -> Result<StepForward> {
    let today = MARKET_DATE;
    let (mut factors, mut knots) = (Vec::new(), Vec::new());
    let (mut factor, mut start) = (1.0_f64, today);
    for (end, tag, rate) in PATH {
        factor *= (-rate * days(start, end) / 365.0).exp();
        factors.push(factor);
        knots.push((end, KnotKind::from_tag(tag, end)?));
        start = end;
    }
    let step = StepForward::from_discount_factors(today, &knots, &factors)?;
    let curve = Curve::Step(step.clone());
    let view = curve.view::<f64>();
    let mut start = today;
    for (end, tag, rate) in PATH {
        let forward = view.forward_rate(start, end)?;
        println!(
            "  {start} -> {end} ({tag:<11})  forward {:.6}%  path {:.4}%",
            forward * 100.0,
            rate * 100.0
        );
        assert!(
            (forward - rate).abs() < 1e-12,
            "between knots the forward is the path"
        );
        start = end;
    }
    for ((end, _, _), f) in PATH.iter().zip(&factors) {
        assert!((view.discount(*end)? - f).abs() < 1e-15);
    }
    Ok(step)
}

// --- 6. Flat inside a window, tagged at its knots -------------------------------
// Inside a window the forward is the same whichever part of it is read: the
// rate only changes when something happens. The tags travel with the curve, so
// risk on a step curve reads by meeting and by turn, the way the desk thinks.
fn inside_a_window(step: &StepForward) -> Result<()> {
    let tags: Vec<String> = step.knot_kinds().iter().map(KnotKind::tag).collect();
    let curve = Curve::Step(step.clone());
    let view = curve.view::<f64>();
    let first = view.forward_rate(date(2026, 11, 3), date(2026, 11, 10))?;
    let second = view.forward_rate(date(2026, 11, 30), date(2026, 12, 7))?;
    println!("two weeks inside one window: {first:.8} {second:.8}; knots {tags:?}");
    assert!((first - second).abs() < 1e-12);
    assert_eq!(
        tags,
        PATH.iter()
            .map(|(_, t, _)| (*t).to_owned())
            .collect::<Vec<_>>()
    );
    Ok(())
}

fn main() -> Result<()> {
    let quotes = quotes()?;
    let (curve, rows, params) = fit(&quotes)?;
    formula(&curve, params)?;
    misfit(&rows);
    svensson(&quotes, &rows)?;
    let step = step_curve()?;
    inside_a_window(&step)
}
