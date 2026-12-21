//! A discount curve at the 2 November 2026 close: what it answers, what it is
//! made of, and what it remembers, in nine steps — the Rust twin of
//! `examples/python/curves/discount_curves.py`, step for step on the same verbs.
//!
//! What it is: the USD SOFR curve a desk marks from its closing par swaps, read
//! the way every pricer reads it, then rebuilt from bare discount factors to
//! show the choices a curve makes between and beyond its pillars, and what a
//! solved curve keeps that a rebuilt one cannot.
//!
//! Convention: a discount factor P(t) is the value today of one unit of
//! currency paid at t. It is the primitive: a zero rate and a forward are
//! readings of it, continuously compounded on the curve's rate day count
//! (ACT/365F unless told otherwise). The USD SOFR OIS curve both discounts USD
//! cash collateralised in USD and projects SOFR, so one curve prices a SOFR swap.
//!
//! What it shows:
//!  1. one statement from the closing sheet to a curve, read at three dates;
//!  2. a zero rate and a forward are arithmetic on the factors;
//!  3. a curve built from dated factors returns them exactly at its pillars;
//!  4. the interpolation scheme decides only what is read between pillars;
//!  5. past its last pillar a curve holds its last forward;
//!  6. a flat curve is one continuously compounded rate;
//!  7. a swap struck at the curve's par rate is worth nothing on it;
//!  8. a solved curve carries the quotes it was solved from; a rebuilt one does not.
//!  9. a long zero-coupon bond separates base risk from terminal assumptions.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The rebuilt curves take their factors from the solved curve,
//! so no data is invented here.
//!
//! Python's `curves.DiscountCurve` is Rust's `Curve::Piecewise` around a
//! `PiecewiseDiscount`; its reads go through `view::<f64>()`.
//!
//! Run:  cargo run -p helixio-examples --example curves-discount_curves

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::BTreeMap;
use std::sync::Arc;

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::trading::presets::{DV01, PAR_LADDER};
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Currency, Curve, DayCountFraction, Interpolation,
    MarketContext, PiecewiseDiscount, PinnedCurve, ProductBuilder, Termination, YieldCurve,
    report_records, template,
};

/// Calendar days from `start` to `end`.
fn days(start: Date, end: Date) -> f64 {
    f64::from((end - start).get_days())
}

/// ACT/365F: the curve's own clock for rates.
fn years(start: Date, end: Date) -> f64 {
    days(start, end) / 365.0
}

/// The dates the curve is read at: one, three, five and ten years out.
fn dates() -> [Date; 4] {
    [
        date(2027, 11, 2),
        date(2029, 11, 2),
        date(2031, 11, 3),
        date(2036, 11, 3),
    ]
}

/// A market that discounts USD and projects SOFR on `curve`.
fn usd_on(curve: impl Into<PinnedCurve> + Clone) -> MarketContext {
    MarketContext::new(MARKET_DATE)
        .with_discount(Currency::USD, curve.clone())
        .with_projection("USD-SOFR", curve)
}

// --- 1. Mark the curve and read it ---------------------------------------------
// The USD recipe knows that a SOFR OIS discounts and projects on one curve, so
// the solved curve sits in the market under `discount(USD)`. Reading it at a
// date gives the factor, the zero rate to that date and, between two dates, the
// forward the curve implies for that window. A factor sits between zero and one
// and falls with time whenever rates are positive: money later is worth less.
fn mark_and_read() -> Result<(MarketContext, Vec<f64>)> {
    let today = MARKET_DATE;
    let usd = CollateralSpec::from(Currency::USD);
    let market =
        MarketContext::new(today).with_recipe_quotes(&usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (solved, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let view = solved.view::<f64>();
    println!(
        "rate day count  {}  pillars {}",
        view.rate_day_count().code(),
        solved.parameter_count()
    );
    let d = dates();
    let mut factors = Vec::new();
    for at in d {
        let factor = view.discount(at)?;
        println!(
            "{at}  discount {factor:.10}  zero {:.6}%",
            view.zero_rate(at)? * 100.0
        );
        factors.push(factor);
    }
    println!(
        "5y5y forward    {:.6}%",
        view.forward_rate(d[2], d[3])? * 100.0
    );
    assert_eq!(view.discount(today)?, 1.0, "a unit paid today is worth one");
    assert!(factors.iter().all(|f| 0.0 < *f && *f < 1.0));
    assert!(
        factors.windows(2).all(|w| w[0] > w[1]),
        "factors fall with time"
    );
    Ok((market, factors))
}

// --- 2. Rates are readings of the factor ---------------------------------------
// A zero rate is minus the log factor over the year fraction; a forward is the
// fall in log factor between two dates over the time between them. Rebuilding
// both from `discount` is the same arithmetic the curve does, so they agree to
// round-off. A desk quotes rates, but a pricer only ever multiplies factors.
fn rates_by_hand(market: &MarketContext, factors: &[f64]) -> Result<()> {
    let (solved, _) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let view = solved.view::<f64>();
    let d = dates();
    let zero_5y = -view.discount(d[2])?.ln() / years(MARKET_DATE, d[2]);
    let by_hand = (factors[2].ln() - factors[3].ln()) / years(d[2], d[3]);
    let forward = view.forward_rate(d[2], d[3])?;
    println!(
        "zero 5Y  curve {:.10}  by hand {zero_5y:.10}",
        view.zero_rate(d[2])?
    );
    println!("5y5y     curve {forward:.10}  by hand {by_hand:.10}");
    assert!((zero_5y - view.zero_rate(d[2])?).abs() < 1e-14);
    assert!((by_hand - forward).abs() < 1e-12);
    Ok(())
}

// --- 3. A curve from dated factors ---------------------------------------------
// The curve a desk receives from elsewhere, or keeps in a file, is a list of
// dated discount factors. Built from them, a curve returns each one exactly at
// its pillar and one at its reference date. Told to form rates on ACT/360, as
// money markets quote, it holds the same factors and rescales every rate by
// 360/365: the day count is how a rate is spoken, not what the curve is.
fn from_factors(pillars: &[(Date, f64)]) -> Result<Curve> {
    let today = MARKET_DATE;
    let piecewise = PiecewiseDiscount::from_discount_factors(today, pillars)?;
    let scheme = piecewise.interpolation().code();
    let rebuilt = Curve::Piecewise(piecewise);
    let act360 = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(today, pillars)?
            .with_rate_day_count(DayCountFraction::Act360),
    );
    let (view, view360) = (rebuilt.view::<f64>(), act360.view::<f64>());
    println!(
        "rebuilt: {} pillars, {scheme}, rates {}",
        rebuilt.parameter_count(),
        view360.rate_day_count().code()
    );
    for &(pillar, factor) in pillars {
        assert_eq!(
            view.discount(pillar)?,
            factor,
            "a pillar returns its factor exactly"
        );
        assert_eq!(view360.discount(pillar)?, factor);
    }
    let ratio = view360.zero_rate(dates()[1])? / view.zero_rate(dates()[1])?;
    println!("ACT/360 zero over ACT/365F zero  {ratio:.10}");
    assert!((ratio - 360.0 / 365.0).abs() < 1e-12);
    Ok(rebuilt)
}

// --- 4. Interpolation decides what is read between pillars ---------------------
// The scheme is a value the curve is built with. Every scheme passes through
// the pillars, so they agree there and differ only between them. Log-linear
// draws the log factor on a straight line in time: the forward is flat within
// a segment, which is what a desk wants for hedging (a quote moves only its own
// segment). A cubic spline smooths the forward instead, so it moves within a
// segment. `read_log_df` asks a scheme the same question the curve asks, on
// year fractions and log factors.
fn interpolation(pillars: &[(Date, f64)]) -> Result<()> {
    let today = MARKET_DATE;
    let schemes = [
        Interpolation::LogLinear,
        Interpolation::MonotoneConvex,
        Interpolation::NaturalCubic,
        Interpolation::TensionSpline { sigma: 3.0 },
        Interpolation::Kruger,
    ];
    let between = date(2030, 11, 4);
    let mut curves = BTreeMap::new();
    let mut readings = Vec::new();
    for scheme in schemes {
        let curve = Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(today, pillars)?.with_interpolation(scheme)?,
        );
        let view = curve.view::<f64>();
        let read = view.discount(between)?;
        println!("{:<15} reads {between}: {read:.10}", scheme.code());
        for &(pillar, factor) in pillars {
            assert!(
                (view.discount(pillar)? - factor).abs() < 1e-15,
                "every scheme reproduces every pillar"
            );
        }
        readings.push(read);
        curves.insert(scheme.code(), curve);
    }
    let spread = readings.iter().copied().fold(f64::MIN, f64::max)
        - readings.iter().copied().fold(f64::MAX, f64::min);
    assert!(spread > 1e-7, "the schemes differ between pillars");
    let ((t1, f1), (t2, f2)) = (pillars[1], pillars[2]);
    let w = days(t1, between) / days(t1, t2);
    let loglinear = curves["loglinear"].view::<f64>();
    assert!((loglinear.discount(between)? - f1.powf(1.0 - w) * f2.powf(w)).abs() < 1e-14);
    let windows = [
        (date(2030, 1, 2), date(2030, 7, 1)),
        (date(2031, 1, 2), date(2031, 7, 1)),
    ];
    let forwards = |code: &str| -> Result<Vec<f64>> {
        let view = curves[code].view::<f64>();
        Ok(windows
            .iter()
            .map(|(a, b)| view.forward_rate(*a, *b))
            .collect::<std::result::Result<_, _>>()?)
    };
    let (flat_fwd, cubic_fwd) = (forwards("loglinear")?, forwards("naturalcubic")?);
    println!("forwards in one segment  loglinear {flat_fwd:?}  naturalcubic {cubic_fwd:?}");
    assert!(
        (flat_fwd[0] - flat_fwd[1]).abs() < 1e-12,
        "log-linear: one forward per segment"
    );
    assert!(
        (cubic_fwd[0] - cubic_fwd[1]).abs() > 1e-7,
        "a spline lets the forward move"
    );
    let taus: Vec<f64> = pillars.iter().map(|(d, _)| years(today, *d)).collect();
    let logs: Vec<f64> = pillars.iter().map(|(_, f)| f.ln()).collect();
    let knots = Interpolation::NaturalCubic
        .read_log_df(&taus, &logs, years(today, between))?
        .exp();
    assert!((knots - curves["naturalcubic"].view::<f64>().discount(between)?).abs() < 1e-14);
    Ok(())
}

// --- 5. Past the last pillar ---------------------------------------------------
// Beyond its last pillar a curve has nothing to interpolate towards, so it
// holds the forward of its last segment and the factor decays at that one
// rate. That is a choice, not a market view: the curve_pin example shows how a
// desk states a view out there instead.
fn extrapolation(rebuilt: &Curve, pillars: &[(Date, f64)]) -> Result<()> {
    let view = rebuilt.view::<f64>();
    let (last, previous) = (pillars[pillars.len() - 1], pillars[pillars.len() - 2]);
    let tail = view.forward_rate(previous.0, last.0)?;
    let beyond = date(2046, 11, 2);
    let expected = last.1 * (-tail * years(last.0, beyond)).exp();
    println!(
        "held forward {:.6}%: factor at {beyond} {:.10}, by the forward {expected:.10}",
        tail * 100.0,
        view.discount(beyond)?
    );
    assert!((view.discount(beyond)? - expected).abs() < 1e-14);
    Ok(())
}

// --- 6. A flat curve ------------------------------------------------------------
// One continuously compounded zero rate and no pillars: the factor to t is
// exp(-r t). It carries no risk parameter of its own, which is why it is the
// first curve a notebook builds and never the one a desk risk-manages on.
fn flat_curve() -> Result<()> {
    let today = MARKET_DATE;
    let five = dates()[2];
    let flat = Curve::flat(today, 0.0385, DayCountFraction::Act365Fixed)?;
    let view = flat.view::<f64>();
    println!(
        "flat 3.85%: factor 5Y {:.10}, parameters {}",
        view.discount(five)?,
        flat.parameter_count()
    );
    assert!((view.discount(five)? - (-0.0385 * years(today, five)).exp()).abs() < 1e-15);
    assert!((view.zero_rate(five)? - 0.0385).abs() < 1e-15);
    assert_eq!(flat.parameter_count(), 0);
    Ok(())
}

// --- 7. Price on the rebuilt curve ---------------------------------------------
// A curve filed as both the USD discount curve and the SOFR projection curve
// prices a SOFR swap. The par rate is the fixed rate that makes the swap worth
// nothing; a swap struck at it is worth nothing, and so is a swap built with
// that number typed in as its fixed rate.
fn price(rebuilt: &Curve) -> Result<ProductBuilder> {
    let on_rebuilt = usd_on(rebuilt.clone());
    let draft = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("7Y".parse::<Termination>()?)?
        .with_notional(25e6);
    let fair = draft.at_par(&on_rebuilt)?;
    let par = fair.par_rate(&on_rebuilt)?;
    println!(
        "7Y par on the rebuilt curve {:.6}%, value {:.6}",
        par * 100.0,
        fair.npv(&on_rebuilt)?
    );
    assert!(fair.npv(&on_rebuilt)?.abs() < 1e-6);
    assert!(
        draft
            .clone()
            .with_fixed_rate(par)
            .build()?
            .npv(&on_rebuilt)?
            .abs()
            < 1e-6
    );
    Ok(draft)
}

// --- 8. Provenance: what a solved curve remembers ------------------------------
// The solved curve carries its ladder: the quotes it reprices. That ladder is
// what turns pillar risk into risk per quote on the sheet. A curve rebuilt from
// the same factors has the same values at its pillars and no ladder, so a book
// on it can report DV01 (a parallel move) but refuses a par ladder: nothing
// records which quote each pillar came from.
fn provenance(market: &MarketContext, rebuilt: &Curve, draft: ProductBuilder) -> Result<()> {
    let today = MARKET_DATE;
    let swap: AnyInstrument = draft.with_fixed_rate(0.0390).build()?;
    let book_on = |curve: PinnedCurve| -> Result<Book> {
        Ok(Book::new()
            .add("SOFR-7Y-RCV", swap.clone(), 1.0)
            .attach_market(usd_on(curve)))
    };
    let (solved, ladder) = market
        .curve(&"discount(USD)".parse()?)
        .expect("the USD curve");
    let carried = PinnedCurve::from(Arc::clone(&solved))
        .with_provenance(ladder.expect("a solved curve's ladder"))?;
    let rows = report_records(&book_on(carried)?.report(&[PAR_LADDER], today)?);
    let (labels, values) = (
        rows["label"].text().expect("text"),
        rows["value"].numbers().expect("numbers"),
    );
    let pairs: Vec<String> = labels
        .iter()
        .zip(values)
        .map(|(l, v)| format!("{l}: {v:.2}"))
        .collect();
    println!("ladder on the solved curve: {{{}}}", pairs.join(", "));
    let tenors: Vec<&str> = USD_SOFR_CLOSE.iter().map(|(_, tenor, _)| *tenor).collect();
    assert_eq!(
        labels.iter().map(String::as_str).collect::<Vec<_>>(),
        tenors,
        "one row per quote on the sheet"
    );
    let seven = values[labels.iter().position(|l| l == "7Y").expect("7Y quoted")];
    assert!(seven < 0.0, "a receiver loses when its own quote rises");
    let bare = PinnedCurve::from(rebuilt.clone());
    let refused = book_on(bare.clone())?
        .report(&[PAR_LADDER], today)
        .expect_err("a rebuilt curve has no ladder");
    println!("rebuilt curve: {refused}");
    let rows = report_records(&book_on(bare)?.report(&[DV01], today)?);
    let dv01: f64 = rows["value"].numbers().expect("numbers").iter().sum();
    println!("rebuilt curve DV01 {dv01:.2}");
    assert!(dv01 < 0.0, "a receiver loses when rates rise");
    Ok(())
}

fn main() -> Result<()> {
    let (market, factors) = mark_and_read()?;
    rates_by_hand(&market, &factors)?;
    let pillars: Vec<(Date, f64)> = dates().into_iter().zip(factors).collect();
    let rebuilt = from_factors(&pillars)?;
    interpolation(&pillars)?;
    extrapolation(&rebuilt, &pillars)?;
    flat_curve()?;
    let draft = price(&rebuilt)?;
    provenance(&market, &rebuilt, draft)?;

    // --- 9. A long zero-coupon bond --------------------------------------------
    // Only redemption remains. Move one input at a time by 0.0001.
    let price = |base, last, ultimate, alpha| -> Result<f64> {
        let curve = Curve::flat(MARKET_DATE, base, DayCountFraction::Act365Fixed)?
            .with_ultimate_forward(date(2046, 11, 2), last, ultimate, alpha)?;
        Ok(100.0 * curve.view::<f64>().discount(date(2086, 11, 2))?)
    };
    let pv = price(0.03, 0.03, 0.04, 0.1)?;
    println!("60Y redemption {pv:.8}");
    for moved in [
        price(0.0301, 0.03, 0.04, 0.1)?,
        price(0.03, 0.0301, 0.04, 0.1)?,
        price(0.03, 0.03, 0.0401, 0.1)?,
        price(0.03, 0.03, 0.04, 0.1001)?,
    ] {
        assert!(moved < pv);
        println!("change {:.8}", moved - pv);
    }
    Ok(())
}
