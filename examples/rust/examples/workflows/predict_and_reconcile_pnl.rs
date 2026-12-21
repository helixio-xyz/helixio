//! Predicting a book's P&L from its risk and reconciling it to the explain, in
//! eight steps — the Rust twin of
//! `examples/python/workflows/predict_and_reconcile_pnl.py`, step for step on
//! the same verbs.
//!
//! What it is: two ways to say why a book made what it made between two
//! markets. The prediction reads the risk at the first market and multiplies
//! it by each input's move (first order), then adds one second-order pass
//! along the whole move (the quadratic). The explain revalues the book step by
//! step, one risk axis at a time, so its legs add up to the actual P&L
//! exactly. The reconciliation lines the two up by axis and names what each
//! leg holds beyond its first order: its own gamma, its cross gamma with the
//! axes moved before it, and a residual.
//!
//! Convention: values are in USD, the book's reporting currency: a EUR trade
//! is valued in EUR and converted to USD, so it carries rate risk and FX risk.
//! A prediction's inputs are the curves' pillars and the FX spot, not the
//! quotes on the sheet. Both readings are within one day and do no IO.
//!
//! What it shows:
//!   1. a close, and a book with rate and FX risk;
//!   2. the sheet re-marked: a second market and the actual P&L;
//!   3. the prediction: first order per axis, the quadratic, a small residual;
//!   4. the explain: one revaluation per axis, summing to the actual P&L;
//!   5. the reconciliation: each leg's difference, decomposed;
//!   6. the ladder's order decides which leg carries the cross gamma;
//!   7. twice the move: about twice the first order, four times the quadratic;
//!   8. a curve shock has no parameter: the prediction refuses, the explain does not.
//!
//! Limitations: no overnight print is published between the two markets, so
//! neither reading has a reset step; `workflows-sofr_desk_day` shows that one.
//! `Book::predicted_pnl(as_of1, as_of2)` reads the same prediction off a
//! market source and is left out: it fetches, and these examples run offline.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE` and `FX_SPOTS` from the shared market
//! in `src/lib.rs`. The re-mark (`USD_MOVE_BP`, `EUR_MOVE_BP`, `EURUSD_MOVE`)
//! is made-up data for illustration.
//!
//! Run:  cargo run -p helixio-examples --example workflows-predict_and_reconcile_pnl

use helixio_examples::{EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Currency, CurrencyPair, ExplainReport, FxRates,
    MarketContext, PredictedPnl, QuoteSheet, Reconciliation, RiskAxis, Scenario, Side, Termination,
    default_order, explain_pnl, predicted_pnl, reconcile, template,
};

// Made-up data for illustration: the move from the close to the re-mark. USD
// par rates rise most in the belly, every EUR par rate falls 2bp, and EUR/USD
// rises half a cent.
const USD_MOVE_BP: [(&str, f64); 12] = [
    ("1M", 1.0),
    ("3M", 1.0),
    ("6M", 2.0),
    ("1Y", 3.0),
    ("2Y", 5.0),
    ("3Y", 6.0),
    ("5Y", 7.0),
    ("7Y", 6.0),
    ("10Y", 4.0),
    ("15Y", 3.0),
    ("20Y", 2.0),
    ("30Y", 2.0),
];
const EUR_MOVE_BP: f64 = -2.0;
const EURUSD_MOVE: f64 = 0.0050;

/// EUR/USD spot at the close, off the shared market.
fn eurusd() -> f64 {
    let (_, _, rate) = FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .expect("the shared market quotes EUR/USD");
    *rate
}

/// The close with `scale` times the move applied to every quote and bootstrapped again.
fn marked(scale: f64) -> Result<MarketContext> {
    let usd_move = |tenor: &str| {
        let (_, bp) = USD_MOVE_BP
            .iter()
            .find(|(t, _)| *t == tenor)
            .expect("a move for every USD tenor");
        *bp
    };
    let usd = QuoteSheet::from_rows(
        USD_SOFR_CLOSE
            .iter()
            .map(|(t, k, r)| (*t, *k, r + scale * usd_move(k) * 1e-4)),
    )?;
    let eur = QuoteSheet::from_rows(
        EUR_CLOSE
            .iter()
            .map(|(t, k, r)| (*t, *k, r + scale * EUR_MOVE_BP * 1e-4)),
    )?;
    let (usd_ccy, eur_ccy): (Currency, Currency) = (Currency::USD, Currency::EUR);
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(CollateralSpec::from(usd_ccy), &usd)?
        .with_recipe_quotes(CollateralSpec::from(eur_ccy), &eur)?
        .with_fx_rates(FxRates::from_quotes(&[(
            CurrencyPair::new(eur_ccy, usd_ccy),
            eurusd() + scale * EURUSD_MOVE,
        )])?))
}

/// `(axis, value)` rows for the axes where the value is not zero.
fn moved<A: ToString>(rows: impl IntoIterator<Item = (A, f64)>) -> Vec<(String, f64)> {
    rows.into_iter()
        .filter(|(_, value)| *value != 0.0)
        .map(|(axis, value)| (axis.to_string(), value))
        .collect()
}

/// The prediction's first order by axis, an input on no axis under an empty name.
fn first_by_axis(predicted: &PredictedPnl) -> Vec<(String, f64)> {
    moved(
        predicted
            .by_axis()
            .into_iter()
            .map(|(axis, value)| (axis.map_or_default(|a| a.to_string()), value)),
    )
}

/// The explain's legs that moved.
fn legs_of(report: &ExplainReport) -> Vec<(String, f64)> {
    moved(report.legs.iter().copied())
}

/// The reconciliation's cross gamma by leg, where it is not zero.
fn cross_of(reconciled: &Reconciliation) -> Vec<(String, f64)> {
    moved(reconciled.rows.iter().map(|row| (row.leg, row.cross_gamma)))
}

/// The value on `axis`.
fn on(rows: &[(String, f64)], axis: &str) -> f64 {
    rows.iter()
        .find(|(a, _)| a == axis)
        .map_or_else(|| panic!("no {axis} row"), |(_, v)| *v)
}

/// The rows as `axis: value` to two decimals.
fn shown(rows: &[(String, f64)]) -> String {
    rows.iter()
        .map(|(axis, value)| format!("{axis}: {value:.2}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn axes(rows: &[(String, f64)]) -> Vec<&str> {
    rows.iter().map(|(axis, _)| axis.as_str()).collect()
}

/// The three swaps, and the book by hand: the USD swaps, plus the EUR swap in USD.
struct Trades {
    usd_5y: AnyInstrument,
    usd_10y: AnyInstrument,
    eur_7y: AnyInstrument,
}

impl Trades {
    fn eur_in_usd(&self, market: &MarketContext) -> Result<f64> {
        Ok(self.eur_7y.npv_in(market, Currency::USD)?)
    }

    fn value(&self, market: &MarketContext) -> Result<f64> {
        Ok(self.usd_5y.npv(market)? + self.usd_10y.npv(market)? + self.eur_in_usd(market)?)
    }
}

// --- 1. Mark the close and build the book ---------------------------------------
// Three swaps traded today: a USD SOFR 5Y receiver, a USD SOFR 10Y payer and a
// EUR ESTR 7Y receiver. The book reports in USD, so the EUR swap's value is its
// EUR value times the EUR/USD rate: that product is where rates and FX meet.
fn build_the_book(close: &MarketContext) -> Result<(Trades, Book)> {
    let (sofr, estr) = (template("USD-SOFR-OIS")?, template("EUR-ESTR-OIS")?);
    let today = MARKET_DATE;
    let usd_5y = sofr
        .swap(today)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_notional(40e6)
        .with_fixed_rate(0.0372)
        .build()?;
    let usd_10y = sofr
        .swap(today)?
        .with_maturity("10Y".parse::<Termination>()?)?
        .with_notional(25e6)
        .with_side(Side::Payer)
        .with_fixed_rate(0.0390)
        .build()?;
    let eur_7y = estr
        .swap(today)?
        .with_maturity("7Y".parse::<Termination>()?)?
        .with_notional(30e6)
        .with_fixed_rate(0.0240)
        .build()?;
    let book = Book::new()
        .add("USD-5Y-RCV", usd_5y.clone(), 1.0)
        .add("USD-10Y-PAY", usd_10y.clone(), 1.0)
        .add("EUR-7Y-RCV", eur_7y.clone(), 1.0)
        .reporting_in(Currency::USD);
    let trades = Trades {
        usd_5y,
        usd_10y,
        eur_7y,
    };
    println!(
        "book at the close: {:.2} USD, of which the EUR swap {:.2} USD",
        trades.value(close)?,
        trades.eur_in_usd(close)?
    );
    Ok((trades, book))
}

// --- 2. Re-mark the sheet ------------------------------------------------------
// The same recipe on the moved quotes gives a second market of the same shape:
// the same curves and pillars, at other values. The actual P&L is the book's
// value on it less its value at the close.
fn remark_the_sheet(trades: &Trades, close: &MarketContext) -> Result<(MarketContext, f64)> {
    let remark = marked(1.0)?;
    let actual = trades.value(&remark)? - trades.value(close)?;
    println!("actual P&L on the re-mark: {actual:.2}");
    assert_eq!(remark.contents(), close.contents(), "the same shape");
    Ok((remark, actual))
}

// --- 3. The prediction from risk -----------------------------------------------
// One row per market input (a curve pillar, the FX spot): the book's risk to it
// at the close times its move. Their sum is the first order. The quadratic is
// one second-order pass along the whole move; what both leave is the residual.
// A converted value is linear in spot, so the FX first order is the EUR
// swap's USD value times spot's relative move.
fn prediction(
    trades: &Trades,
    book: &Book,
    close: &MarketContext,
    remark: &MarketContext,
    actual: f64,
) -> Result<PredictedPnl> {
    let predicted = predicted_pnl(book, close, remark)?;
    let first = first_by_axis(&predicted);
    println!(
        "first order by axis over {} inputs: {}",
        predicted.records().len(),
        shown(&first)
    );
    println!(
        "first order {:.2} + quadratic {:.2}",
        predicted.first_order(),
        predicted.quadratic
    );
    println!(
        "residual {:.2} of actual {:.2}",
        predicted.residual,
        predicted.actual()
    );
    assert!((predicted.actual() - actual).abs() < 1e-6 && predicted.resets == 0.0);
    let summed: f64 = predicted.rows.iter().map(|(_, value)| value).sum();
    assert!((summed - predicted.first_order()).abs() < 1e-6);
    let fx_by_hand = trades.eur_in_usd(close)? * EURUSD_MOVE / eurusd();
    assert!((on(&first, "fx") - fx_by_hand).abs() < 1e-6);
    assert!((on(&first, "rate") + on(&first, "fx") - predicted.first_order()).abs() < 1e-6);
    let miss = predicted.actual() - predicted.first_order();
    assert!(
        (miss - predicted.quadratic).abs() < 0.01 * predicted.quadratic.abs(),
        "first order misses by the quadratic"
    );
    assert!((miss - predicted.quadratic - predicted.residual).abs() < 1e-6);
    Ok(predicted)
}

// --- 4. The explain by revaluation ---------------------------------------------
// The ladder moves one axis at a time, in its default order (rates before FX),
// and revalues the book after each step. The legs are differences of values,
// so they add up to the actual P&L with nothing left over.
fn explanation(
    trades: &Trades,
    book: &Book,
    close: &MarketContext,
    remark: &MarketContext,
    actual: f64,
) -> Result<ExplainReport> {
    let explained = explain_pnl(book, close, remark, &default_order())?;
    let legs = legs_of(&explained);
    println!(
        "explain legs: {} sum {:.2}",
        shown(&legs),
        explained.explained()
    );
    assert!(explained.order == default_order() && axes(&legs) == ["rate", "fx"]);
    assert!((explained.explained() - actual).abs() < 1e-6);
    assert!((explained.actual() - actual).abs() < 1e-6);
    let fx_by_hand = trades.eur_in_usd(remark)? * EURUSD_MOVE / (eurusd() + EURUSD_MOVE);
    assert!((on(&legs, "fx") - fx_by_hand).abs() < 1e-6, "FX moved last");
    Ok(explained)
}

// --- 5. The reconciliation -----------------------------------------------------
// Leg by leg: the first order, the revaluation, and their difference split
// into own gamma (the axis's own curvature), cross gamma (with the axes moved
// before it) and a residual. Rates and FX cross through the EUR swap: spot's
// move acting on the EUR value's move. It lands on the FX leg, which moved
// second, and is what that leg holds beyond its first order.
fn reconciliation(
    predicted: &PredictedPnl,
    explained: &ExplainReport,
    actual: f64,
) -> Reconciliation {
    let reconciled = reconcile(predicted, explained);
    for row in &reconciled.rows {
        assert!((row.difference - (row.explained - row.predicted)).abs() < 1e-9);
        let parts = row.own_gamma + row.cross_gamma + row.residual;
        assert!((row.difference - parts).abs() < 1e-9);
        if row.explained != 0.0 {
            println!(
                "{:>5}: {:>10.2} {:>10.2} {:>10.2} {:>10.2} {:>10.2} {:>10.2}",
                row.leg.to_string(),
                row.predicted,
                row.explained,
                row.difference,
                row.own_gamma,
                row.cross_gamma,
                row.residual
            );
        }
    }
    let cross = cross_of(&reconciled);
    println!(
        "total difference {:.2}, total residual {:.2}",
        reconciled.total_difference(),
        reconciled.total_residual()
    );
    let own = moved(reconciled.rows.iter().map(|row| (row.leg, row.own_gamma)));
    assert!(axes(&cross) == ["fx"] && axes(&own) == ["rate"]);
    let by_hand = on(&legs_of(explained), "fx") - on(&first_by_axis(predicted), "fx");
    assert!(
        (on(&cross, "fx") - by_hand).abs() < 0.01 * by_hand.abs(),
        "the FX leg's excess over its first order"
    );
    let miss = predicted.actual() - predicted.first_order();
    assert!((reconciled.total_difference() - miss).abs() < 1e-6);
    assert!((reconciled.total_residual() - predicted.residual).abs() < 1e-6);
    assert!(
        reconciled.total_residual().abs() < 1e-4 * actual.abs(),
        "small against the move"
    );
    reconciled
}

// --- 6. The ladder's order -----------------------------------------------------
// Move FX first and its leg is exactly its first order: spot moved on the EUR
// swap's value at the close. The cross gamma moves to the rate leg. The total,
// the prediction and the total residual do not depend on the order.
fn ladder_order(
    book: &Book,
    close: &MarketContext,
    remark: &MarketContext,
    predicted: &PredictedPnl,
    reconciled: &Reconciliation,
) -> Result<()> {
    let fx_first = explain_pnl(book, close, remark, &[RiskAxis::Fx, RiskAxis::Rate])?;
    let swapped = reconcile(predicted, &fx_first);
    let (legs_fx_first, cross_fx_first) = (legs_of(&fx_first), cross_of(&swapped));
    println!(
        "FX first: {} cross gamma on {:?}",
        shown(&legs_fx_first),
        axes(&cross_fx_first)
    );
    let first_fx = on(&first_by_axis(predicted), "fx");
    assert!((on(&legs_fx_first, "fx") - first_fx).abs() < 1e-6);
    assert!((fx_first.explained() - predicted.actual()).abs() < 1e-6);
    assert!((on(&cross_fx_first, "rate") - on(&cross_of(reconciled), "fx")).abs() < 1e-9);
    assert!((swapped.total_residual() - reconciled.total_residual()).abs() < 1e-6);
    Ok(())
}

// --- 7. Twice the move ---------------------------------------------------------
// Double every quote's move. The first order roughly doubles (the pillars
// the risk is read on are not quite linear in the quotes), the quadratic
// quadruples and the residual, third order, grows about eightfold: the
// prediction is a reading for small moves, and the residual says when a move
// is no longer small.
fn twice_the_move(book: &Book, close: &MarketContext, predicted: &PredictedPnl) -> Result<()> {
    let doubled = predicted_pnl(book, close, &marked(2.0)?)?;
    let ratios = [
        doubled.first_order() / predicted.first_order(),
        doubled.quadratic / predicted.quadratic,
        doubled.residual / predicted.residual,
    ];
    println!(
        "twice the move: quadratic {:.2}, residual {:.2}",
        doubled.quadratic, doubled.residual
    );
    println!(
        "ratios, first order, quadratic, residual: {:.2} {:.2} {:.2}",
        ratios[0], ratios[1], ratios[2]
    );
    assert!(1.9 < ratios[0] && ratios[0] < 2.1);
    assert!(3.9 < ratios[1] && ratios[1] < 4.1);
    assert!(7.0 < ratios[2] && ratios[2] < 9.0);
    Ok(())
}

// --- 8. A move the prediction cannot see ---------------------------------------
// A scenario that shifts the par quotes bootstraps again, like the re-mark, and
// predicts. One that shocks the curves themselves moves no pillar: the risk
// has no coordinate for it, so the prediction refuses and the explain, which
// only revalues, attributes it.
fn curve_shock(book: &Book, close: &MarketContext) -> Result<()> {
    let quotes_up = close.under(&Scenario::new("quotes +5bp").shift(
        "rate_quotes(discount(USD))".parse::<helixrs::Selector>()?,
        0.0005,
    ))?;
    println!(
        "quotes +5bp predicts {:.2} to first order",
        predicted_pnl(book, close, &quotes_up)?.first_order()
    );
    let curves_up = close
        .under(&Scenario::new("curves +5bp").shift("rate".parse::<helixrs::Selector>()?, 0.0005))?;
    let refused =
        predicted_pnl(book, close, &curves_up).expect_err("a curve shock must not be predicted");
    assert!(refused.to_string().contains("scenario shock"));
    let shocked = explain_pnl(book, close, &curves_up, &default_order())?;
    println!(
        "curves +5bp: prediction refused, explained {:.2}",
        shocked.explained()
    );
    assert_eq!(axes(&legs_of(&shocked)), ["rate"]);
    Ok(())
}

fn main() -> Result<()> {
    let close = marked(0.0)?;
    let (trades, book) = build_the_book(&close)?;
    let (remark, actual) = remark_the_sheet(&trades, &close)?;
    let predicted = prediction(&trades, &book, &close, &remark, actual)?;
    let explained = explanation(&trades, &book, &close, &remark, actual)?;
    let reconciled = reconciliation(&predicted, &explained, actual);
    ladder_order(&book, &close, &remark, &predicted, &reconciled)?;
    twice_the_move(&book, &close, &predicted)?;
    curve_shock(&book, &close)
}
