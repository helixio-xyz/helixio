//! A sheet bound to a recipe whose segments overlap: the binder takes the
//! segments in recipe order and drops a later segment's quote that overlaps
//! an earlier one, reporting it; `refuse` refuses such a sheet and `allow`
//! binds every quote, overlapping or not.

use crate::common::d;

use helixrs::statics::recipes::{Overlap, recipe_for};
use helixrs::statics::templates::registry;
use helixrs::{
    Bound, CalibrationOptions, CentralBank, CollateralSpec, CurveId, CurveRecipe, FxSwapQuote,
    Locator, MarketContext, Period, QuoteSheet, RecipeQuoteError, WindowEnd, YieldCurve,
    bind_sheet, calibrate_curve_helpers, fx_swap_calibration_instrument,
};
use jiff::civil::Date;

fn usd() -> CollateralSpec {
    CollateralSpec::Currency("USD".parse().expect("a currency"))
}

fn tenor(s: &str) -> Locator {
    Locator::Tenor(s.parse::<Period>().expect("a tenor"))
}

fn window(start: jiff::civil::Date, end: jiff::civil::Date) -> Locator {
    Locator::Window(WindowEnd::Date(start), WindowEnd::Date(end))
}

fn contract(code: &str) -> Locator {
    Locator::Contract(code.to_owned())
}

/// The examples' market date: Monday 2 November 2026, spot Wednesday 4th.
fn base() -> MarketContext {
    MarketContext::new(d(2026, 11, 2))
}

/// Each kind of calibration instrument a recipe binds starts accruing where its instrument
/// does: a deposit on the trade date, a meeting window cut back to spot at
/// spot, a future and a forward OIS window at their own starts, an FX swap
/// on its near value date.
#[test]
fn a_calibration_instrument_reads_its_accrual_start() {
    let sheet = QuoteSheet::new()
        .with("USD-SOFR-DEPO", tenor("1W"), 0.0395)
        // The 28 October decision's window opened on the 29th, before spot,
        // so the binder cuts it back to spot.
        .with(
            "USD-SOFR-MeetingOIS",
            Locator::Date(d(2026, 10, 28)),
            0.0393,
        )
        .with("USD-SOFR-3M-FUT", contract("MAR27"), 96.225);
    let calibration_instruments = base()
        .recipe_calibration_instruments(&usd(), &sheet)
        .expect("binds");
    let starts: Vec<_> = calibration_instruments
        .iter()
        .map(helixrs::CalibrationInstrument::accrual_start)
        .collect();
    assert_eq!(
        starts,
        [
            Some(d(2026, 11, 2)),
            Some(d(2026, 11, 4)),
            Some(d(2027, 3, 17)),
        ]
    );

    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let forward = helixrs::window_calibration_instrument(
        "USD-SOFR-OIS",
        &ois,
        d(2027, 9, 15),
        d(2027, 12, 15),
        0.037,
        1.0,
    )
    .expect("builds");
    assert_eq!(forward.accrual_start(), Some(d(2027, 9, 15)));

    let fx = registry::lookup("EUR-USD-FXSWAP").expect("registered");
    let swap = fx_swap_calibration_instrument(
        "EUR-USD-FXSWAP",
        &fx,
        d(2026, 11, 2),
        "3M".parse().expect("a tenor"),
        FxSwapQuote::Outright(1.1620),
        1.0,
        1.1600,
    )
    .expect("builds");
    // helixio dates an FX-swap calibration instrument's near leg today (its stored spot is the
    // valuation-date rate), so the swap starts on the trade date.
    assert_eq!(swap.accrual_start(), Some(d(2026, 11, 2)));
}

fn usd_recipe() -> CurveRecipe {
    recipe_for(&usd()).expect("shipped")
}

fn bind(recipe: &CurveRecipe, sheet: &QuoteSheet) -> Result<Bound, RecipeQuoteError> {
    bind_sheet(recipe, sheet, &base(), 1.0)
}

/// The Fed decisions from the 28 October 2026 one on, as the market's seeded
/// schedule dates them, each with the date its window opens.
fn fed() -> Vec<(Date, Date)> {
    let schedule = base().try_meetings(&CentralBank::Fed).expect("seeded");
    schedule
        .decisions()
        .iter()
        .filter(|decision| **decision >= d(2026, 10, 28))
        .map(|decision| (*decision, schedule.effective_of(*decision)))
        .collect()
}

/// The examples' USD sheet with an overnight deposit at the last print: the
/// 9 December meeting, three futures from DEC26 and two swaps.
fn straddling_sheet() -> QuoteSheet {
    QuoteSheet::new()
        .with("USD-SOFR-DEPO", tenor("1D"), 0.0395)
        .with(
            "USD-SOFR-MeetingOIS",
            Locator::Date(d(2026, 12, 9)),
            0.03816,
        )
        .with("USD-SOFR-3M-FUT", contract("DEC26"), 96.105)
        .with("USD-SOFR-3M-FUT", contract("MAR27"), 96.225)
        .with("USD-SOFR-3M-FUT", contract("JUN27"), 96.310)
        .with("USD-SOFR-OIS", tenor("2Y"), 0.03745)
        .with("USD-SOFR-OIS", tenor("3Y"), 0.03731)
}

fn labels(bound: &Bound) -> Vec<String> {
    bound
        .calibration_instruments
        .iter()
        .map(helixrs::CalibrationInstrument::column_label)
        .collect()
}

/// A sheet whose segments meet cleanly — an overnight deposit, the meetings
/// chained from spot, futures from the last meeting pillar on, swaps past the
/// last future — keeps every quote, and solves to the curve the same sheet
/// solves to with trimming off, bit for bit.
#[test]
fn segments_that_meet_cleanly_keep_every_quote() {
    let fed = fed();
    let last_pillar = fed[4].1;
    let mut sheet = QuoteSheet::new().with("USD-SOFR-DEPO", tenor("1D"), 0.0395);
    for (decision, _) in &fed[..4] {
        sheet.push("USD-SOFR-MeetingOIS", Locator::Date(*decision), 0.0385);
    }
    // Quarterly contracts from the first starting on or after the last pillar.
    for (code, price) in [("JUN27", 96.30), ("SEP27", 96.35), ("DEC27", 96.40)] {
        sheet.push("USD-SOFR-3M-FUT", contract(code), price);
    }
    for (t, r) in [("2Y", 0.0368), ("3Y", 0.0370), ("5Y", 0.0376)] {
        sheet.push("USD-SOFR-OIS", tenor(t), r);
    }
    let trimmed = bind(&usd_recipe(), &sheet).expect("binds");
    assert!(trimmed.dropped.is_empty(), "{:?}", trimmed.dropped);
    assert_eq!(trimmed.calibration_instruments.len(), sheet.entries().len());
    assert!(
        trimmed.calibration_instruments[5]
            .accrual_start()
            .expect("dated")
            >= last_pillar
    );

    let allowed = bind(&usd_recipe().with_overlap(Overlap::Allow), &sheet).expect("binds");
    let options = CalibrationOptions::default();
    let (a, _) = calibrate_curve_helpers(&base(), &trimmed.calibration_instruments, &options)
        .expect("solves");
    let (b, _) = calibrate_curve_helpers(&base(), &allowed.calibration_instruments, &options)
        .expect("solves");
    let id = CurveId::Discount(usd());
    let (ca, _) = a.curve(&id).expect("pinned");
    let (cb, _) = b.curve(&id).expect("pinned");
    assert_eq!(ca.parameters(), cb.parameters());
}

/// Quotes of one segment are never measured against each other: adjacent
/// futures, each starting where the last ends, are both kept.
#[test]
fn adjacent_quotes_in_one_segment_are_kept() {
    let sheet = QuoteSheet::new()
        .with("USD-SOFR-DEPO", tenor("1D"), 0.0395)
        .with("USD-SOFR-3M-FUT", contract("MAR27"), 96.225)
        .with("USD-SOFR-3M-FUT", contract("JUN27"), 96.310);
    let bound = bind(&usd_recipe(), &sheet).expect("binds");
    assert!(bound.dropped.is_empty());
    assert_eq!(labels(&bound), ["1D", "MAR27", "JUN27"]);
}

/// A future starting before the last meeting pillar is dropped and reported
/// with the meeting it overlaps; the next contract is kept, and the curve's
/// forward from the meeting pillar to that contract's start is the flat
/// forward out to its pillar.
#[test]
fn a_future_straddling_the_last_meeting_pillar_is_dropped() {
    let bound = bind(&usd_recipe(), &straddling_sheet()).expect("binds");
    assert_eq!(bound.dropped.len(), 1, "{:?}", bound.dropped);
    let dropped = &bound.dropped[0];
    assert_eq!(dropped.template, "USD-SOFR-3M-FUT");
    assert_eq!(dropped.locator, contract("DEC26"));
    assert_eq!(dropped.value, 96.105);
    assert_eq!(dropped.start, d(2026, 12, 16));
    assert_eq!(dropped.handover, d(2027, 1, 28));
    assert!(dropped.overlapped_by.contains("2026-12-09"), "{dropped}");
    assert_eq!(
        labels(&bound),
        [
            "1D",
            dropped.overlapped_by.as_str(),
            "MAR27",
            "JUN27",
            "2Y",
            "3Y"
        ]
    );

    let (market, _) = calibrate_curve_helpers(
        &base(),
        &bound.calibration_instruments,
        &CalibrationOptions::default(),
    )
    .expect("solves");
    let (curve, _) = market.curve(&CurveId::Discount(usd())).expect("pinned");
    let view = curve.view::<f64>();
    let log_df = |at: Date| view.discount(at).expect("df").ln();
    let per_day = |a: Date, b: Date| (log_df(a) - log_df(b)) / f64::from((b - a).get_days());
    let mar27 = bound.calibration_instruments[2].pillar;
    let gap = per_day(d(2027, 1, 28), d(2027, 3, 17));
    let contract = per_day(d(2027, 3, 17), mar27);
    assert!((gap - contract).abs() < 1e-15, "{gap} vs {contract}");
}

/// A spot-starting quote whose pillar falls inside the futures strip is
/// dropped; the first swap maturing past the strip is kept.
#[test]
fn a_swap_inside_the_futures_strip_is_dropped() {
    let mut sheet = QuoteSheet::new().with("USD-SOFR-DEPO", tenor("1D"), 0.0395);
    let contracts = [
        "MAR27", "JUN27", "SEP27", "DEC27", "MAR28", "JUN28", "SEP28", "DEC28", "MAR29", "JUN29",
        "SEP29",
    ];
    for code in contracts {
        sheet.push("USD-SOFR-3M-FUT", contract(code), 96.3);
    }
    for (t, r) in [
        ("2Y", 0.037),
        ("3Y", 0.0371),
        ("4Y", 0.0372),
        ("5Y", 0.0374),
    ] {
        sheet.push("USD-SOFR-OIS", tenor(t), r);
    }
    let bound = bind(&usd_recipe(), &sheet).expect("binds");
    let dropped: Vec<String> = bound
        .dropped
        .iter()
        .map(|q| q.locator.to_string())
        .collect();
    assert_eq!(dropped, ["2Y", "3Y"]);
    assert!(bound.dropped.iter().all(|q| q.overlapped_by == "SEP29"));
    assert_eq!(bound.dropped[0].handover, d(2029, 12, 19));
    assert!(labels(&bound).ends_with(&["4Y".to_owned(), "5Y".to_owned()]));
}

/// A one-week deposit and the first decision's window cut back to spot are
/// nested spot-starting quotes: both are kept.
#[test]
fn a_meeting_window_cut_to_spot_is_kept_after_a_one_week_deposit() {
    let sheet = QuoteSheet::new()
        .with("USD-SOFR-DEPO", tenor("1W"), 0.0395)
        .with(
            "USD-SOFR-MeetingOIS",
            Locator::Date(d(2026, 10, 28)),
            0.0393,
        );
    let bound = bind(&usd_recipe(), &sheet).expect("binds");
    assert!(bound.dropped.is_empty(), "{:?}", bound.dropped);
    assert_eq!(bound.calibration_instruments.len(), 2);
}

/// A turn is never dropped and moves no handover: a year-end turn inside a
/// future's accrual leaves the future kept.
#[test]
fn a_year_end_turn_inside_a_futures_period_is_kept() {
    let sheet = QuoteSheet::new()
        .with("USD-SOFR-DEPO", tenor("1D"), 0.0395)
        .with(
            "USD-SOFR-MeetingOIS",
            window(d(2026, 12, 31), d(2027, 1, 4)),
            0.0465,
        )
        .with("USD-SOFR-3M-FUT", contract("DEC26"), 96.105)
        .with("USD-SOFR-3M-FUT", contract("MAR27"), 96.225);
    let bound = bind(&usd_recipe(), &sheet).expect("binds");
    assert!(bound.dropped.is_empty(), "{:?}", bound.dropped);
    assert_eq!(bound.calibration_instruments.len(), 4);
}

/// The same rule binds a cross-collateral recipe: FX swaps, then basis. A
/// basis quote maturing on or before the last FX swap's pillar is dropped,
/// reported against that FX swap; later ones are kept.
#[test]
fn a_basis_quote_inside_the_fx_swaps_is_dropped() {
    let key = CollateralSpec::under_csa("EUR".parse().unwrap(), "USD".parse().unwrap());
    let recipe = recipe_for(&key).expect("shipped");
    let market = base().with_fx_rates(
        helixrs::FxRates::from_quotes(&[(
            helixrs::CurrencyPair::new("EUR".parse().unwrap(), "USD".parse().unwrap()),
            1.16,
        )])
        .expect("well formed"),
    );
    let sheet = QuoteSheet::new()
        .with("EUR-USD-FXSWAP", tenor("6M"), 1.1640)
        .with("EUR-USD-FXSWAP", tenor("18M"), 1.1720)
        .with("EUR-USD-ESTR-SOFR-BASIS", tenor("1Y"), -0.0010)
        .with("EUR-USD-ESTR-SOFR-BASIS", tenor("2Y"), -0.0012)
        .with("EUR-USD-ESTR-SOFR-BASIS", tenor("5Y"), -0.0015);
    let bound = bind_sheet(&recipe, &sheet, &market, 1.0).expect("binds");
    let dropped: Vec<String> = bound
        .dropped
        .iter()
        .map(|q| format!("{} {}", q.template, q.locator))
        .collect();
    assert_eq!(dropped, ["EUR-USD-ESTR-SOFR-BASIS 1Y"]);
    assert_eq!(bound.dropped[0].overlapped_by, "18M");
    assert_eq!(labels(&bound), ["6M", "18M", "2Y", "5Y"]);
}

/// A recipe of one segment has nothing to trim: every NDF outright binds, and
/// each starts on the trade date the NDF calibration instrument's near leg is dated.
#[test]
fn a_single_segment_ndf_recipe_keeps_every_quote() {
    let key = CollateralSpec::under_csa("KRW".parse().unwrap(), "USD".parse().unwrap());
    let recipe = recipe_for(&key).expect("shipped");
    let market = base().with_fx_rates(
        helixrs::FxRates::from_quotes(&[(
            helixrs::CurrencyPair::new("USD".parse().unwrap(), "KRW".parse().unwrap()),
            1400.0,
        )])
        .expect("well formed"),
    );
    let mut sheet = QuoteSheet::new();
    for (t, outright) in [
        ("1M", 1398.0),
        ("3M", 1394.0),
        ("6M", 1388.0),
        ("1Y", 1377.0),
    ] {
        sheet.push("KRW-USD-NDF", tenor(t), outright);
    }
    let bound = bind_sheet(&recipe, &sheet, &market, 1.0).expect("binds");
    assert!(bound.dropped.is_empty(), "{:?}", bound.dropped);
    assert_eq!(bound.calibration_instruments.len(), 4);
    assert!(
        bound
            .calibration_instruments
            .iter()
            .all(|r| r.accrual_start() == Some(d(2026, 11, 2)))
    );
}

/// `allow` binds every quote, overlapping or not.
#[test]
fn allow_keeps_todays_binding() {
    let sheet = straddling_sheet();
    let bound = bind(&usd_recipe().with_overlap(Overlap::Allow), &sheet).expect("binds");
    assert!(bound.dropped.is_empty());
    assert_eq!(bound.calibration_instruments.len(), sheet.entries().len());
}

/// `refuse` refuses a sheet in which a quote would be dropped, naming both.
#[test]
fn refuse_names_both_quotes() {
    let err = bind(
        &usd_recipe().with_overlap(Overlap::Refuse),
        &straddling_sheet(),
    )
    .expect_err("overlaps");
    let RecipeQuoteError::Overlap {
        template,
        locator,
        start,
        kept,
        handover,
        ..
    } = &err
    else {
        panic!("an overlap refusal, not {err}")
    };
    assert_eq!(template, "USD-SOFR-3M-FUT");
    assert_eq!(locator, "DEC26");
    assert_eq!(*start, d(2026, 12, 16));
    assert!(kept.contains("2026-12-09"), "{kept}");
    assert_eq!(*handover, d(2027, 1, 28));
    let message = err.to_string();
    for part in [
        "USD-SOFR-3M-FUT",
        "DEC26",
        "2026-12-16",
        "2027-01-28",
        "trim",
    ] {
        assert!(message.contains(part), "{part} missing from {message}");
    }
}

/// A recipe build reports what it dropped on the solve of the discount curve
/// it builds, and nothing on a sheet whose segments meet cleanly.
#[test]
fn the_recipe_solve_records_the_dropped_quotes() {
    let options = CalibrationOptions::default();
    let (_, solves) =
        helixrs::calibrate_recipe(&base(), &usd(), &straddling_sheet(), &options).expect("solves");
    let discount = CurveId::Discount(usd());
    let solve = solves
        .iter()
        .find(|s| s.roles.contains(&discount))
        .expect("the discount solve");
    let dropped: Vec<String> = solve
        .dropped
        .iter()
        .map(|q| q.locator.to_string())
        .collect();
    assert_eq!(dropped, ["DEC26"]);
    assert!(solve.dropped[0].overlapped_by.contains("2026-12-09"));
    assert!(
        solves
            .iter()
            .filter(|s| !s.roles.contains(&discount))
            .all(|s| s.dropped.is_empty())
    );

    let clean = QuoteSheet::new()
        .with("USD-SOFR-DEPO", tenor("1D"), 0.0395)
        .with("USD-SOFR-3M-FUT", contract("MAR27"), 96.225)
        .with("USD-SOFR-OIS", tenor("2Y"), 0.03745);
    let (_, solves) = helixrs::calibrate_recipe(&base(), &usd(), &clean, &options).expect("solves");
    assert!(solves.iter().all(|s| s.dropped.is_empty()));
}

/// The market a recipe builds keeps what it dropped, under the curve, and a
/// second mark from a clean sheet clears it; the curve has one pillar per
/// kept quote, and a quote-space scenario re-solves from the kept quotes.
#[test]
fn the_market_lists_what_its_recipe_build_dropped() {
    let discount = CurveId::Discount(usd());
    let marked = base()
        .with_recipe_quotes(usd(), &straddling_sheet())
        .expect("solves");
    let listed = marked.dropped_quotes();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, discount);
    assert_eq!(listed[0].1.template, "USD-SOFR-3M-FUT");
    assert_eq!(listed[0].1.locator, contract("DEC26"));

    let kept = straddling_sheet().entries().len() - 1;
    let (curve, _) = marked.curve(&discount).expect("pinned");
    assert_eq!(curve.parameter_count(), kept);
    let shocked = marked
        .under(&helixrs::Scenario::new("quotes").with(
            helixrs::Selector::rate_quotes(discount.clone()),
            helixrs::Shift::Parallel(0.0010),
        ))
        .expect("re-solves");
    let refit = shocked.curve_refit(&discount).expect("a refit");
    assert_eq!(refit.quotes().len(), kept);

    let clean = QuoteSheet::new()
        .with("USD-SOFR-DEPO", tenor("1D"), 0.0395)
        .with("USD-SOFR-OIS", tenor("2Y"), 0.03745);
    let remarked = marked.with_recipe_quotes(usd(), &clean).expect("solves");
    assert!(remarked.dropped_quotes().is_empty());
}
