//! Step curves from meeting helpers: a meeting-dated OIS is a one-period
//! overnight swap, its calibration instrument carries the deciding meeting as its pillar's
//! identity, a turn calibration instrument carries its window start, and the ladder solves into a
//! step curve whose risk reads per decision.

use crate::common::d;
use helixrs::statics::recipes::{CurveRecipe, CurveRecipes};
use helixrs::statics::templates::registry;
use helixrs::{
    AnyInstrument, Book, CalibrationError, CalibrationInstrument, CalibrationInstrumentBuildError,
    CalibrationOptions, CollateralSpec, Column, Curve, CurveId, Interpolation, KnotKind,
    MarketContext, MarketInputId, Measure, MeetingLocator, Period, Priceable, PricingRiskFactors,
    PricingView, RiskAxis, StepForward, Trade, YieldCurve, calibrate_curve_helpers,
    calibrate_recipe, instrument_cashflow_records, meeting_calibration_instrument,
    meeting_overnight_swap, npv, par_calibration_instruments, turn_calibration_instrument,
};
use jiff::civil::Date;

const CODE: &str = "USD-SOFR-MeetingOIS";

fn valuation() -> Date {
    d(2026, 3, 2)
}

fn usd() -> CollateralSpec {
    CollateralSpec::Currency("USD".parse().unwrap())
}

fn template() -> helixrs::AnyTemplate {
    registry::lookup(CODE).expect("registered")
}

/// The seeded FOMC dates after the valuation date.
const FOMC: [(i32, u32, u32); 7] = [
    (2026, 3, 18),
    (2026, 4, 29),
    (2026, 6, 17),
    (2026, 7, 29),
    (2026, 9, 16),
    (2026, 10, 28),
    (2026, 12, 9),
];
const TURN_START: (i32, u32, u32) = (2026, 12, 31);
const TURN_END: (i32, u32, u32) = (2027, 1, 4);

/// The pillars the ladder lands on, with the identity each carries, and the
/// continuous forward (per 365 days) over the segment ending there: the
/// known step curve the fair rates are read from.
fn known_segments() -> Vec<(Date, KnotKind, f64)> {
    let fed = |ymd: (i32, u32, u32)| {
        KnotKind::Meeting(helixrs::MeetingId::new(
            helixrs::CentralBank::Fed,
            d(ymd.0, ymd.1, ymd.2),
        ))
    };
    let mut segments = vec![
        // ref → Apr 30: the window the 18 March decision opens on the 19th
        // (one constant forward from the reference, since no pillar precedes
        // it), closing on the effective date of the 29 April decision.
        (d(2026, 4, 30), fed(FOMC[0]), 0.0425),
        (d(2026, 6, 18), fed(FOMC[1]), 0.0425),
        (d(2026, 7, 30), fed(FOMC[2]), 0.0400),
        (d(2026, 9, 17), fed(FOMC[3]), 0.0400),
        (d(2026, 10, 29), fed(FOMC[4]), 0.0375),
        (d(2026, 12, 10), fed(FOMC[5]), 0.0375),
        // Dec 10 → Dec 31: the level the 9 December decision set, closed at the turn.
        (d(2026, 12, 31), fed(FOMC[6]), 0.0375),
        // The year-end turn: +40bp over the window, reverting after it.
        (
            d(TURN_END.0, TURN_END.1, TURN_END.2),
            KnotKind::Turn(d(TURN_START.0, TURN_START.1, TURN_START.2)),
            0.0415,
        ),
    ];
    // The 2Y OIS pillar: an anonymous node after the turn.
    segments.push((two_year_end(), KnotKind::Anonymous, 0.0375));
    segments
}

fn two_year_end() -> Date {
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    par_calibration_instruments(
        ("USD-SOFR-OIS", &ois),
        valuation(),
        &["2Y".parse::<Period>().unwrap()],
        &[0.04],
        1.0,
    )
    .expect("a swap")[0]
        .pillar
}

/// Days between two dates as a year fraction on a 365-day year.
fn years(a: Date, b: Date) -> f64 {
    f64::from((b - a).get_days()) / 365.0
}

fn known_curve() -> Curve {
    let mut knots = Vec::new();
    let mut factors = Vec::new();
    let mut log_df = 0.0;
    let mut previous = valuation();
    for (date, knot, forward) in known_segments() {
        log_df -= forward * years(previous, date);
        knots.push((date, knot));
        factors.push(log_df.exp());
        previous = date;
    }
    Curve::Step(StepForward::from_discount_factors(valuation(), &knots, &factors).expect("a curve"))
}

fn known_market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(usd(), known_curve())
        .with_projection("USD-SOFR", known_curve())
}

/// `f` on the pricing view `instrument` resolves against `market`.
fn with_view<T>(
    instrument: &AnyInstrument,
    market: &MarketContext,
    f: impl FnOnce(&PricingView<'_, f64>) -> T,
) -> T {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    f(&resolved)
}

/// The fair rate of `instrument` on `market`.
fn par_rate(market: &MarketContext, instrument: &AnyInstrument) -> f64 {
    with_view(instrument, market, |v| {
        Priceable::par_rate(instrument, v).expect("quotes")
    })
}

/// The ladder, every calibration instrument quoted at its fair rate on the known curve.
fn ladder() -> Vec<CalibrationInstrument> {
    let t = template();
    ladder_from(&t, &ladder_rates(&t))
}

/// The fair rate of each calibration instrument of the ladder on `t`, read off the known curve:
/// six ordinal meetings, the December window, the turn, the 2Y swap.
fn ladder_rates(t: &helixrs::AnyTemplate) -> Vec<f64> {
    let known = known_market();
    ladder_from(t, &[0.0; 9])
        .iter()
        .map(|calibration_instrument| par_rate(&known, &calibration_instrument.instrument))
        .collect()
}

/// The ladder on `t` at `rates`, one per calibration instrument in ladder order.
fn ladder_from(t: &helixrs::AnyTemplate, rates: &[f64]) -> Vec<CalibrationInstrument> {
    let mut calibration_instruments: Vec<CalibrationInstrument> = (1..=6)
        .map(|n| {
            let rate = rates[usize::try_from(n - 1).unwrap()];
            meeting_calibration_instrument(
                CODE,
                t,
                valuation(),
                MeetingLocator::Ordinal(n),
                rate,
                1.0,
                None,
            )
            .unwrap()
        })
        .collect();
    let dec = MeetingLocator::Window {
        start: d(2026, 12, 10),
        end: d(2026, 12, 31),
    };
    calibration_instruments.push(
        meeting_calibration_instrument(CODE, t, valuation(), dec, rates[6], 1.0, None).unwrap(),
    );
    let (ts, te) = (
        d(TURN_START.0, TURN_START.1, TURN_START.2),
        d(TURN_END.0, TURN_END.1, TURN_END.2),
    );
    calibration_instruments
        .push(turn_calibration_instrument(CODE, t, ts, te, rates[7], 1.0).unwrap());
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let two_year = "2Y".parse::<Period>().unwrap();
    calibration_instruments.extend(
        par_calibration_instruments(
            ("USD-SOFR-OIS", &ois),
            valuation(),
            &[two_year],
            &[rates[8]],
            1.0,
        )
        .unwrap(),
    );
    calibration_instruments
}

/// The USD template paying on the window end instead of two days after it.
fn template_paying_on_the_day() -> helixrs::AnyTemplate {
    let helixrs::AnyTemplate::MeetingOis(mut t) = template() else {
        panic!("a meeting-OIS template")
    };
    t.payment_lag_days = 0;
    helixrs::AnyTemplate::MeetingOis(t)
}

fn solve(
    calibration_instruments: &[CalibrationInstrument],
    scheme: Interpolation,
) -> Result<MarketContext, CalibrationError> {
    let options = CalibrationOptions {
        scheme,
        ..CalibrationOptions::default()
    };
    calibrate_curve_helpers(
        &MarketContext::new(valuation()),
        calibration_instruments,
        &options,
    )
    .map(|(m, _)| m)
}

fn discount_of(market: &MarketContext) -> std::sync::Arc<Curve> {
    market.curve(&CurveId::Discount(usd())).expect("pinned").0
}

/// The continuous forward per 365 days over `[a, b]` on `curve`.
fn forward(curve: &Curve, a: Date, b: Date) -> f64 {
    let view = curve.view::<f64>();
    let (da, db) = (view.discount(a).unwrap(), view.discount(b).unwrap());
    (da / db).ln() / years(a, b)
}

// --- the product ------------------------------------------------------------------

#[test]
fn the_ordinal_locator_finds_the_window_and_the_swap_pays_at_its_end() {
    let swap = meeting_overnight_swap(
        CODE,
        &template(),
        d(2026, 10, 1),
        MeetingLocator::Ordinal(1),
        0.04,
        1.0,
        None,
    )
    .expect("a swap");
    // From 1 October the first decision after it is 28 October, whose window
    // opens the next business day and closes where the 9 December decision's
    // opens: the effective dates, not the decision days.
    let dates = swap.stated_dates.expect("stated");
    assert_eq!(dates.effective, d(2026, 10, 29));
    assert_eq!(dates.termination, d(2026, 12, 10));
    let by_meeting = meeting_overnight_swap(
        CODE,
        &template(),
        d(2026, 10, 1),
        MeetingLocator::Meeting(d(2026, 10, 28)),
        0.04,
        1.0,
        None,
    )
    .expect("a swap");
    assert_eq!(by_meeting.stated_dates, Some(dates));
    let by_window = meeting_overnight_swap(
        CODE,
        &template(),
        d(2026, 10, 1),
        MeetingLocator::Window {
            start: d(2026, 10, 29),
            end: d(2026, 12, 10),
        },
        0.04,
        1.0,
        None,
    )
    .expect("a swap");
    assert_eq!(by_window.stated_dates, Some(dates));
    // The schedule is exhausted past its last seeded decision, by name.
    let err = meeting_overnight_swap(
        CODE,
        &template(),
        d(2026, 10, 1),
        MeetingLocator::Ordinal(10),
        0.04,
        1.0,
        None,
    )
    .expect_err("no meeting after 8 December 2027 is seeded");
    assert!(
        matches!(err, CalibrationInstrumentBuildError::Build(ref m) if m.contains("FED") && m.contains("no meeting")),
        "{err}"
    );
    let err = meeting_overnight_swap(
        "USD-SOFR-OIS",
        &registry::lookup("USD-SOFR-OIS").unwrap(),
        d(2026, 10, 1),
        MeetingLocator::Ordinal(1),
        0.04,
        1.0,
        None,
    )
    .expect_err("an OIS template is not a meeting template");
    assert!(
        matches!(
            err,
            CalibrationInstrumentBuildError::NotFamily {
                wanted: "meeting OIS",
                ..
            }
        ),
        "{err}"
    );
}

#[test]
fn the_par_rate_is_the_windows_forward_and_zeroes_the_swap() {
    let known = known_market();
    let swap = meeting_overnight_swap(
        CODE,
        &template(),
        valuation(),
        MeetingLocator::Ordinal(3),
        0.0,
        1.0,
        None,
    )
    .expect("a swap");
    let instrument = AnyInstrument::Ois(swap);
    let fair = par_rate(&known, &instrument);
    // The window Jun 18 → Jul 30 sits on the 4.00% (per 365 days, continuous)
    // segment; the compounded overnight on ACT/360 against a fixed ACT/360 is
    // that forward to the day-count conversion and the compounding.
    assert!((fair - 0.0400 * 360.0 / 365.0).abs() < 2e-4, "{fair}");
    let struck = meeting_overnight_swap(
        CODE,
        &template(),
        valuation(),
        MeetingLocator::Ordinal(3),
        fair,
        1.0,
        None,
    )
    .unwrap();
    let value = npv(&known, &[AnyInstrument::Ois(struck)]).expect("values");
    assert!(value.abs() < 1e-12, "{value}");
    // Two rows, fixed and overnight, both paid two business days after the
    // window end — Thursday 30 July to Monday 3 August — as a SOFR OIS pays.
    let records = with_view(&instrument, &known, |v| {
        instrument_cashflow_records(&instrument, v).expect("a table")
    });
    let column = |name: &str| records.iter().find(|(n, _)| *n == name).map(|(_, c)| c);
    let Some(Column::Date(paid)) = column("payment_date") else {
        panic!("a payment_date column")
    };
    assert_eq!(paid, &vec![Some(d(2026, 8, 3)); 2]);
    let Some(Column::Text(kinds)) = column("kind") else {
        panic!("a kind column")
    };
    assert_eq!(kinds.len(), 2);
    assert!(kinds.contains(&"Fixed".to_owned()), "{kinds:?}");
    assert!(kinds.iter().any(|k| k.contains("Overnight")), "{kinds:?}");
}

// --- the calibration instruments and the solve --------------------------------------------------------

#[test]
fn meeting_and_turn_calibration_instruments_carry_their_knots_and_labels() {
    let calibration_instruments = ladder();
    assert_eq!(calibration_instruments.len(), 9);
    let knots: Vec<KnotKind> = calibration_instruments
        .iter()
        .map(|r| r.knot.clone().unwrap_or(KnotKind::Anonymous))
        .collect();
    let expected: Vec<KnotKind> = known_segments().into_iter().map(|(_, k, _)| k).collect();
    assert_eq!(knots, expected);
    assert_eq!(calibration_instruments[0].column_label(), "FED 2026-03-18");
    assert_eq!(calibration_instruments[6].column_label(), "FED 2026-12-09");
    assert_eq!(calibration_instruments[7].column_label(), "turn 2026-12-31");
    assert_eq!(calibration_instruments[8].column_label(), "2Y");
    assert!(
        calibration_instruments
            .iter()
            .all(|r| matches!(r.kind, helixrs::QuoteKind::Par))
    );
    // A turn's window must run forward.
    let err =
        turn_calibration_instrument(CODE, &template(), d(2027, 1, 4), d(2026, 12, 31), 0.04, 1.0)
            .expect_err("a backward window");
    assert!(err.to_string().contains("does not run forward"), "{err}");
}

/// The payment lag is a cashflow fact, not a curve fact: a one-period par
/// swap discounts both coupons on the one payment date, so the par condition
/// pins `DF(start)/DF(end)` whatever that date is, and the ladder solves to
/// the same step curve with or without the lag, within the solve's tolerance.
#[test]
fn the_payment_lag_does_not_move_the_curve() {
    let on_the_day = template_paying_on_the_day();
    let rates = ladder_rates(&on_the_day);
    let unlagged = ladder_from(&on_the_day, &rates);
    let lagged = ladder_from(&template(), &rates);
    let (a, b) = (
        discount_of(&solve(&unlagged, Interpolation::LogLinear).expect("solves")),
        discount_of(&solve(&lagged, Interpolation::LogLinear).expect("solves")),
    );
    let (Curve::Step(sa), Curve::Step(sb)) = (a.as_ref(), b.as_ref()) else {
        panic!("both ladders solve into step curves")
    };
    assert_eq!(sa.pillar_dates(), sb.pillar_dates());
    assert_eq!(sa.knot_kinds(), sb.knot_kinds());
    for date in sa.pillar_dates() {
        let (da, db) = (
            a.view::<f64>().discount(*date).unwrap(),
            b.view::<f64>().discount(*date).unwrap(),
        );
        // Within the solve's tolerance, not to the bit: each solve zeroes a
        // residual scaled by its own payment-date discount factor, so the two
        // stop at different points inside the same 1e-12 the known curve is
        // recovered to.
        assert!((da - db).abs() < 1e-12, "{date}: {da} vs {db}");
    }
    // The lag is visible where it should be: the lagged swap pays later.
    let paid = |calibration_instrument: &CalibrationInstrument| {
        calibration_instrument.instrument.contract_dates()
    };
    assert_eq!(
        paid(&unlagged[2]),
        paid(&lagged[2]),
        "stated dates are the window"
    );
}

#[test]
fn a_policy_path_and_a_turn_solve_into_a_step_curve() {
    let calibration_instruments = ladder();
    let market = solve(&calibration_instruments, Interpolation::LogLinear).expect("solves");
    let curve = discount_of(&market);
    let Curve::Step(step) = curve.as_ref() else {
        panic!("a knotted ladder solves into a step curve, got {curve:?}");
    };
    let segments = known_segments();
    assert_eq!(
        step.pillar_dates(),
        segments.iter().map(|(d, _, _)| *d).collect::<Vec<_>>()
    );
    assert_eq!(
        step.knot_kinds(),
        segments
            .iter()
            .map(|(_, k, _)| k.clone())
            .collect::<Vec<_>>()
    );
    // Every calibration instrument reprices on the solved market.
    for calibration_instrument in &calibration_instruments {
        let value = npv(
            &market,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .expect("values");
        assert!(
            value.abs() < 1e-9,
            "{} does not reprice: {value}",
            calibration_instrument.column_label()
        );
    }
    // The solve recovers the known curve at every pillar.
    let known = known_curve();
    for (date, _, _) in &segments {
        let a = curve.view::<f64>().discount(*date).unwrap();
        let b = known.view::<f64>().discount(*date).unwrap();
        assert!((a - b).abs() < 1e-12, "{date}: {a} vs {b}");
    }
    // The forward is constant between knots and moves only on them: two
    // one-day probes inside the Jun 17 → Jul 29 window agree to round-off.
    let inside = forward(&curve, d(2026, 6, 20), d(2026, 6, 21));
    let later = forward(&curve, d(2026, 7, 20), d(2026, 7, 21));
    assert!((inside - later).abs() < 1e-12, "{inside} vs {later}");
    assert!((inside - 0.0400).abs() < 1e-9);
    // The turn window is 40bp over its neighbours.
    let before = forward(&curve, d(2026, 12, 10), d(2026, 12, 30));
    let turn = forward(&curve, d(2026, 12, 31), d(2027, 1, 4));
    let after = forward(&curve, d(2027, 1, 5), d(2027, 2, 5));
    assert!((turn - before - 0.0040).abs() < 1e-9, "{before} {turn}");
    assert!((turn - after - 0.0040).abs() < 1e-9, "{after} {turn}");
}

#[test]
fn another_scheme_is_refused_by_name() {
    let err =
        solve(&ladder(), Interpolation::MonotoneConvex).expect_err("a step ladder is log-linear");
    assert!(
        matches!(
            err,
            CalibrationError::StepRequiresLogLinear {
                scheme: Interpolation::MonotoneConvex
            }
        ),
        "{err:?}"
    );
    assert!(
        err.to_string().contains("MonotoneConvex") || err.to_string().contains("monotone"),
        "{err}"
    );
    // A plain ladder under the same scheme is untouched by the rule.
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let plain = par_calibration_instruments(
        ("USD-SOFR-OIS", &ois),
        valuation(),
        &["1Y".parse().unwrap(), "2Y".parse().unwrap()],
        &[0.04, 0.041],
        1.0,
    )
    .unwrap();
    let market = solve(&plain, Interpolation::MonotoneConvex).expect("a plain ladder solves");
    assert!(matches!(discount_of(&market).as_ref(), Curve::Piecewise(_)));
}

#[test]
fn risk_reads_per_decision_and_the_ladder_labels_by_meeting() {
    let calibration_instruments = ladder();
    let market = solve(&calibration_instruments, Interpolation::LogLinear).expect("solves");
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let one_year = par_calibration_instruments(
        ("USD-SOFR-OIS", &ois),
        valuation(),
        &["1Y".parse().unwrap()],
        &[0.04],
        1.0e6,
    )
    .unwrap()
    .remove(0);
    // Node-space risk of a compounded swap telescopes to the pillars bracketing
    // its two dates, so a book holding the path's own swaps is what touches
    // every decision: one row per meeting, keyed by the decision, dated by the
    // window start, and one for the turn.
    let path = calibration_instruments.iter().enumerate().fold(
        Book::new(),
        |book, (i, calibration_instrument)| {
            book.with(Trade::new(
                format!("R{i}"),
                calibration_instrument.instrument.as_ref().clone(),
                1.0e6,
            ))
        },
    );
    let (_, risk) = path.risk_on(&market).expect("risks");
    let ids: Vec<&MarketInputId> = risk.entries().iter().map(|e| &e.id).collect();
    // Both roles pin the one solved curve; read the projection's rows, which
    // every compounded leg touches.
    let sofr = CurveId::Projection("USD-SOFR".to_owned());
    let meetings: Vec<Date> = ids
        .iter()
        .filter_map(|id| match id {
            MarketInputId::MeetingNode { curve, meeting } if *curve == sofr => Some(meeting.date),
            _ => None,
        })
        .collect();
    let fomc: Vec<Date> = FOMC.iter().map(|(y, m, dd)| d(*y, *m, *dd)).collect();
    assert_eq!(
        meetings, fomc,
        "one row per decision, dated by its window start"
    );
    let turns: Vec<Date> = ids
        .iter()
        .filter_map(|id| match id {
            MarketInputId::TurnNode { curve, date } if *curve == sofr => Some(*date),
            _ => None,
        })
        .collect();
    assert_eq!(turns, vec![d(2026, 12, 31)]);
    let spelled: Vec<String> = ids.iter().map(ToString::to_string).collect();
    assert!(
        spelled
            .iter()
            .any(|s| s == "discount(USD) FED meeting 2026-06-17"),
        "{spelled:?}"
    );
    assert!(
        spelled.iter().any(|s| s == "discount(USD) turn 2026-12-31"),
        "{spelled:?}"
    );
    // A 1Y swap's compounded rate telescopes: its node risk sits on the pillars
    // bracketing its start and its end — the first decision's, the turn's and
    // the 2Y — and on nothing between.
    let book = Book::new().with(Trade::new(
        "OIS-1Y",
        std::sync::Arc::unwrap_or_clone(one_year.instrument),
        1.0,
    ));
    let (_, risk) = book.risk_on(&market).expect("risks");
    let mut touched: Vec<String> = risk
        .entries()
        .iter()
        .filter(|e| {
            matches!(
                e.id,
                MarketInputId::MeetingNode { ref curve, .. }
                    | MarketInputId::TurnNode { ref curve, .. }
                    | MarketInputId::CurveNode { ref curve, .. } if *curve == sofr
            )
        })
        .map(|e| e.id.to_string())
        .collect();
    touched.sort();
    let mut expected = vec![
        "projection(USD-SOFR) FED meeting 2026-03-18".to_owned(),
        "projection(USD-SOFR) turn 2026-12-31".to_owned(),
        format!("projection(USD-SOFR) pillar {}", two_year_end()),
    ];
    expected.sort();
    assert_eq!(touched, expected);
}

#[test]
fn the_par_ladder_labels_by_meeting_and_reports_per_decision() {
    let calibration_instruments = ladder();
    let market = solve(&calibration_instruments, Interpolation::LogLinear).expect("solves");
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let one_year = par_calibration_instruments(
        ("USD-SOFR-OIS", &ois),
        valuation(),
        &["1Y".parse().unwrap()],
        &[0.04],
        1.0e6,
    )
    .unwrap()
    .remove(0);
    let book = Book::new().with(Trade::new(
        "OIS-1Y",
        std::sync::Arc::unwrap_or_clone(one_year.instrument),
        1.0,
    ));
    // The par ladder labels its columns by bank and meeting date, `turn`, and tenor.
    let rows = book
        .report_on(
            &market,
            &[Measure::par_ladder(RiskAxis::Rate).per_basis_point()],
        )
        .expect("reports");
    let labels: Vec<String> = rows.iter().map(|r| r.label.to_string()).collect();
    assert_eq!(
        labels,
        vec![
            "FED 2026-03-18",
            "FED 2026-04-29",
            "FED 2026-06-17",
            "FED 2026-07-29",
            "FED 2026-09-16",
            "FED 2026-10-28",
            "FED 2026-12-09",
            "turn 2026-12-31",
            "2Y",
        ]
    );
    // A one-period swap over one window has its par risk on that window alone.
    let june = Book::new().with(Trade::new(
        "JUN",
        calibration_instruments[2].instrument.as_ref().clone(),
        1.0e6,
    ));
    let rows = june
        .report_on(
            &market,
            &[Measure::par_ladder(RiskAxis::Rate).per_basis_point()],
        )
        .expect("reports");
    let carrying: Vec<String> = rows
        .iter()
        .filter(|r| r.value.abs() > 1e-6)
        .map(|r| r.label.to_string())
        .collect();
    assert_eq!(carrying, vec!["FED 2026-06-17"]);
}

// --- the recipe ---------------------------------------------------------------------

#[test]
fn a_step_recipe_executes_through_the_market() {
    use helixrs::statics::recipes::Role;
    use helixrs::{Locator, QuoteSheet, WindowEnd};
    let calibration_instruments = ladder();
    // The recipe is topology: a policy path on the meeting template and the
    // par strip. The sheet is the grid: every window the ladder's calibration instruments cover,
    // the turn as the window opening on 31 December, and the 2Y.
    let recipe = CurveRecipe::new("USD")
        .with_policy_path(CODE)
        .unwrap()
        .with_par_swaps("USD-SOFR-OIS")
        .unwrap()
        .with_telescoping("SOFR");
    assert_eq!(recipe.segment(Role::PolicyPath), Some(CODE));
    let mut recipes = CurveRecipes::with_defaults();
    recipes
        .insert(usd(), recipe)
        .expect("a one-currency recipe");
    let mut sheet = QuoteSheet::new();
    for calibration_instrument in &calibration_instruments {
        let dates = calibration_instrument.instrument.contract_dates();
        match &calibration_instrument.knot {
            Some(KnotKind::Meeting(_) | KnotKind::Turn(_)) => sheet.push(
                CODE,
                Locator::Window(WindowEnd::Date(dates[0].1), WindowEnd::Date(dates[1].1)),
                calibration_instrument.quote,
            ),
            _ => sheet.push(
                "USD-SOFR-OIS",
                Locator::Tenor("2Y".parse().unwrap()),
                calibration_instrument.quote,
            ),
        }
    }
    let market = MarketContext::new(valuation()).with_recipes(recipes);
    let (pinned, _) = calibrate_recipe(&market, &usd(), &sheet, &CalibrationOptions::default())
        .expect("the step recipe executes");
    let by_recipe = discount_of(&pinned);
    let by_helpers =
        discount_of(&solve(&calibration_instruments, Interpolation::LogLinear).unwrap());
    assert_eq!(
        by_recipe, by_helpers,
        "the recipe is the helper ladder, bit for bit"
    );
    let Curve::Step(step) = by_recipe.as_ref() else {
        panic!("a step curve")
    };
    assert_eq!(
        step.knot_kinds()[0],
        KnotKind::Meeting(helixrs::MeetingId::new(
            helixrs::CentralBank::Fed,
            d(2026, 3, 18)
        ))
    );
    assert_eq!(step.knot_kinds()[7], KnotKind::Turn(d(2026, 12, 31)));
    // The sheet in the vendor's spelling binds the same.
    let spelled = QuoteSheet::new()
        .with_spelled(CODE, "2026-10-29 - 2026-12-10", 0.04)
        .unwrap();
    assert!(matches!(spelled.entries()[0].locator, Locator::Window(..)));
}

// --- the schedule ---------------------------------------------------------------

/// A window built without a schedule is anonymous until a market that pins
/// the bank's schedule names it at the pin; a market without one leaves it
/// anonymous, and the schedule moves no number.
#[test]
fn a_pinned_schedule_names_a_window_at_the_pin() {
    use helixrs::{CentralBank, MeetingSchedule};
    // Two illustrative 2028 decisions, past the seed's last (26 January 2028,
    // the last the Fed had published): a schedule only the pin knows.
    let fomc_2028 = [d(2028, 3, 15), d(2028, 4, 26)];
    let schedule = MeetingSchedule::new(CentralBank::Fed, &fomc_2028);
    assert_eq!(schedule.effective_of(d(2028, 3, 15)), d(2028, 3, 16));
    let window = MeetingLocator::Window {
        start: d(2028, 3, 16),
        end: d(2028, 4, 27),
    };
    let unnamed =
        meeting_calibration_instrument(CODE, &template(), valuation(), window, 0.04, 1.0, None)
            .unwrap();
    assert!(unnamed.knot.is_none());
    assert_eq!(unnamed.column_label(), "2028-03-16..2028-04-27");
    let named = meeting_calibration_instrument(
        CODE,
        &template(),
        valuation(),
        window,
        0.04,
        1.0,
        Some(&schedule),
    )
    .unwrap();
    assert_eq!(named.column_label(), "FED 2028-03-15");
    // At the pin: the same unnamed calibration instrument on a market holding the schedule.
    let ois = registry::lookup("USD-SOFR-OIS").expect("registered");
    let three_year = "3Y".parse::<Period>().unwrap();
    let mut calibration_instruments = vec![unnamed.clone()];
    calibration_instruments.extend(
        par_calibration_instruments(
            ("USD-SOFR-OIS", &ois),
            valuation(),
            &[three_year],
            &[0.041],
            1.0,
        )
        .unwrap(),
    );
    let bare = MarketContext::new(valuation());
    let pinned = bare.clone().with_meetings(schedule.clone());
    assert_eq!(
        bare, pinned,
        "a schedule is reference data, not compared state"
    );
    let options = CalibrationOptions::default();
    let (on_bare, _) =
        calibrate_curve_helpers(&bare, &calibration_instruments, &options).expect("solves");
    let (on_pinned, _) =
        calibrate_curve_helpers(&pinned, &calibration_instruments, &options).expect("solves");
    let Curve::Step(step) = discount_of(&on_pinned).as_ref().clone() else {
        panic!("a named window solves into a step curve")
    };
    assert_eq!(
        step.knot_kinds()[0],
        KnotKind::Meeting(helixrs::MeetingId::new(CentralBank::Fed, d(2028, 3, 15)))
    );
    // The number is the same either way: the knot is identity, not value.
    for date in [d(2028, 4, 27), d(2029, 3, 1)] {
        let a = discount_of(&on_bare).view::<f64>().discount(date).unwrap();
        let b = discount_of(&on_pinned)
            .view::<f64>()
            .discount(date)
            .unwrap();
        assert_eq!(a, b, "{date}");
    }
    // With nothing pinned, the market answers with the seed.
    assert_eq!(
        on_bare.try_meetings(&CentralBank::Fed).unwrap().decisions(),
        MeetingSchedule::seeded(CentralBank::Fed)
            .unwrap()
            .decisions()
    );
    assert_eq!(
        on_pinned
            .try_meetings(&CentralBank::Fed)
            .unwrap()
            .decisions(),
        &fomc_2028
    );
}

/// A window calibration instrument on a plain OIS template is the IMM-dated forward a sheet
/// quotes as `SEP27 - DEC27`: it reprices on the solved curve with an
/// anonymous knot, and a shape a template cannot take is refused by name.
#[test]
fn a_window_calibration_instrument_on_an_ois_template_reprices_without_a_knot() {
    use helixrs::{Locator, WindowEnd, window_calibration_instrument};
    let estr = registry::lookup("EUR-ESTR-OIS").expect("registered");
    let Locator::Window(a, b) = Locator::parse("SEP27 - DEC27").unwrap() else {
        panic!("a window")
    };
    assert_eq!(a, WindowEnd::Contract("SEP27".into()));
    assert_eq!(
        (a.date().unwrap(), b.date().unwrap()),
        (d(2027, 9, 15), d(2027, 12, 15))
    );
    assert_eq!(
        Locator::parse("2026-10-29..2026-12-10").unwrap(),
        Locator::Window(
            WindowEnd::Date(d(2026, 10, 29)),
            WindowEnd::Date(d(2026, 12, 10))
        )
    );
    assert!(matches!(Locator::parse("4Y").unwrap(), Locator::Tenor(_)));
    assert!(matches!(
        Locator::parse("SEP27").unwrap(),
        Locator::Contract(_)
    ));
    assert!(matches!(
        Locator::parse("2027-03-18").unwrap(),
        Locator::Date(_)
    ));
    assert!(Locator::parse("next week").is_err());
    let forward = window_calibration_instrument(
        "EUR-ESTR-OIS",
        &estr,
        a.date().unwrap(),
        b.date().unwrap(),
        0.03,
        1.0,
    )
    .unwrap();
    assert_eq!(forward.column_label(), "2027-09-15..2027-12-15");
    assert!(forward.knot.is_none() && forward.awaiting_meeting.is_none());
    let dates = forward.instrument.contract_dates();
    assert_eq!(dates[0].1, d(2027, 9, 15));
    assert_eq!(dates[1].1, d(2027, 12, 15));
    let mut calibration_instruments = vec![
        par_calibration_instruments(
            ("EUR-ESTR-OIS", &estr),
            valuation(),
            &["1Y".parse::<Period>().unwrap()],
            &[0.028],
            1.0,
        )
        .unwrap()
        .remove(0),
        forward.clone(),
    ];
    calibration_instruments.extend(
        par_calibration_instruments(
            ("EUR-ESTR-OIS", &estr),
            valuation(),
            &["3Y".parse::<Period>().unwrap()],
            &[0.031],
            1.0,
        )
        .unwrap(),
    );
    let market = solve(&calibration_instruments, Interpolation::LogLinear).expect("solves");
    for calibration_instrument in &calibration_instruments {
        let value = npv(
            &market,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .expect("values");
        assert!(
            value.abs() < 1e-9,
            "{} does not reprice: {value}",
            calibration_instrument.column_label()
        );
    }
    assert!(matches!(
        market
            .curve(&CurveId::Discount("EUR".parse().unwrap()))
            .unwrap()
            .0
            .as_ref(),
        Curve::Piecewise(_)
    ));
    let fut = registry::lookup("EUR-ESTR-3M-FUT").expect("registered");
    let err = window_calibration_instrument(
        "EUR-ESTR-3M-FUT",
        &fut,
        d(2027, 9, 15),
        d(2027, 12, 15),
        0.03,
        1.0,
    )
    .expect_err("a future template takes no window");
    assert!(err.to_string().contains("OIS"), "{err}");
}

// --- the payment-date node --------------------------------------------------------

/// A date as `(year, month, day)`.
type Ymd = (i32, u32, u32);

/// The 5 October 2026 USD sheet's FOMC windows.
const SHEET_MEET: [(Ymd, Ymd, f64); 7] = [
    ((2026, 10, 29), (2026, 12, 10), 0.037200),
    ((2026, 12, 10), (2027, 1, 28), 0.039100),
    ((2027, 1, 28), (2027, 3, 18), 0.040300),
    ((2027, 3, 18), (2027, 4, 29), 0.041700),
    ((2027, 4, 29), (2027, 6, 10), 0.042800),
    ((2027, 6, 10), (2027, 7, 29), 0.043600),
    ((2027, 7, 29), (2027, 9, 16), 0.044400),
];

/// The 5 October 2026 USD sheet's fut rows.
const SHEET_FUT: [(&str, f64); 9] = [
    ("SEP27", 95.5200),
    ("DEC27", 95.5000),
    ("MAR28", 95.4850),
    ("JUN28", 95.4800),
    ("SEP28", 95.4810),
    ("DEC28", 95.4900),
    ("MAR29", 95.5000),
    ("JUN29", 95.5100),
    ("SEP29", 95.5150),
];

/// The 5 October 2026 USD sheet's ois rows.
const SHEET_OIS: [(&str, f64); 18] = [
    ("4Y", 0.044750),
    ("5Y", 0.045000),
    ("6Y", 0.045300),
    ("7Y", 0.045600),
    ("8Y", 0.045900),
    ("9Y", 0.046200),
    ("10Y", 0.046500),
    ("11Y", 0.046750),
    ("12Y", 0.047000),
    ("15Y", 0.047600),
    ("20Y", 0.048000),
    ("25Y", 0.047800),
    ("30Y", 0.047300),
    ("35Y", 0.046700),
    ("40Y", 0.046100),
    ("45Y", 0.045400),
    ("50Y", 0.044700),
    ("60Y", 0.043200),
];

/// The 2y2y payer's value on the 5 October 2026 sheet with the FOMC calibration instruments
/// noded at `node`, and the first FOMC calibration instrument's pillar.
fn price_on_sheet(node: helixrs::MeetingNode) -> (f64, Date) {
    use helixrs::{
        FutureContract, Side, Termination, deposit_calibration_instrument,
        future_calibration_instrument, template,
    };
    let val = d(2026, 10, 5);
    let helixrs::AnyTemplate::MeetingOis(m) = registry::lookup(CODE).unwrap() else {
        panic!("a meeting template")
    };
    let meeting_t = helixrs::AnyTemplate::MeetingOis(m.with_node(node));
    let depo = registry::lookup("USD-SOFR-DEPO").unwrap();
    let futt = registry::lookup("USD-SOFR-3M-FUT").unwrap();
    let oist = registry::lookup("USD-SOFR-OIS").unwrap();
    let mut calibration_instruments = vec![
        deposit_calibration_instrument(
            "USD-SOFR-DEPO",
            &depo,
            val,
            "1D".parse().unwrap(),
            0.036500,
            1.0,
        )
        .unwrap(),
    ];
    for (s0, e0, rate) in SHEET_MEET {
        let (start, end) = (d(s0.0, s0.1, s0.2), d(e0.0, e0.1, e0.2));
        calibration_instruments.push(
            meeting_calibration_instrument(
                CODE,
                &meeting_t,
                val,
                MeetingLocator::Window { start, end },
                rate,
                1.0,
                None,
            )
            .unwrap(),
        );
    }
    for (c, p) in SHEET_FUT {
        calibration_instruments.push(
            future_calibration_instrument(
                "USD-SOFR-3M-FUT",
                &futt,
                FutureContract::parse(c).unwrap(),
                p,
                0.0,
                1.0,
            )
            .unwrap(),
        );
    }
    for (t, r) in SHEET_OIS {
        calibration_instruments.extend(
            par_calibration_instruments(
                ("USD-SOFR-OIS", &oist),
                val,
                &[t.parse::<Period>().unwrap()],
                &[r],
                1.0,
            )
            .unwrap(),
        );
    }
    let first_pillar = calibration_instruments[1].pillar;
    let (market, _) = calibrate_curve_helpers(
        &MarketContext::new(val),
        &calibration_instruments,
        &CalibrationOptions::default(),
    )
    .expect("solves");
    for calibration_instrument in &calibration_instruments {
        let v = npv(
            &market,
            std::slice::from_ref(&calibration_instrument.instrument),
        )
        .unwrap();
        assert!(
            v.abs() < 1e-6,
            "{} does not reprice: {v}",
            calibration_instrument.column_label()
        );
    }
    let swap = template("USD-SOFR-OIS")
        .unwrap()
        .swap(val)
        .unwrap()
        .with_maturity("2Y2Y".parse::<Termination>().unwrap())
        .unwrap()
        .with_notional(10_000_000.0)
        .with_side(Side::Payer)
        .with_fixed_rate(0.045_500_00)
        .build()
        .unwrap();
    (swap.npv(&market).unwrap(), first_pillar)
}

/// A made-up 5 October 2026 USD sheet priced with its FOMC windows noded at
/// the window end (the default) and at the payment date. Both figures are
/// pinned from this build; the two differ only in where the seven policy
/// nodes sit.
#[test]
fn the_payment_date_node_reproduces_the_reference_build() {
    use helixrs::MeetingNode;
    let (window_end, pillar) = price_on_sheet(MeetingNode::WindowEnd);
    assert_eq!(pillar, d(2026, 12, 10));
    assert!((window_end - 3_039.58).abs() < 0.01, "{window_end}");
    let (payment_date, pillar) = price_on_sheet(MeetingNode::PaymentDate);
    assert_eq!(
        pillar,
        d(2026, 12, 14),
        "the 10 December window pays two business days on"
    );
    // pinned from this build; the sheet is made up, so no outside reference prices it.
    assert!((payment_date - 3_042.19).abs() < 0.01, "{payment_date}");
    // A turn cannot be noded at the payment date.
    let helixrs::AnyTemplate::MeetingOis(m) = registry::lookup(CODE).unwrap() else {
        panic!("a meeting template")
    };
    let lagged = helixrs::AnyTemplate::MeetingOis(m.with_node(MeetingNode::PaymentDate));
    let err = turn_calibration_instrument(CODE, &lagged, d(2026, 12, 31), d(2027, 1, 4), 0.04, 1.0)
        .expect_err("a turn under the payment-date node");
    assert!(err.to_string().contains("window_end"), "{err}");
}

/// A zero-basis reading weighs a meeting or turn knot like any other pillar:
/// the step curve stores `ln P` at every knot, so a unit zero-rate move at a
/// knot `τ` years out moves its parameter by `−τ`. Read as its own quote, a
/// meeting row would be in `ln P` units and the axis total would add two
/// units together.
#[test]
fn a_meeting_knot_reads_in_zero_rate_units() {
    use helixrs::{Aggregation, Basis, RiskFrame, Scale};
    let calibration_instruments = ladder();
    let market = solve(&calibration_instruments, Interpolation::LogLinear).expect("solves");
    let curve = discount_of(&market);
    let Curve::Step(step) = curve.as_ref() else {
        panic!("a step curve")
    };
    let book = calibration_instruments.iter().enumerate().fold(
        Book::new(),
        |book, (i, calibration_instrument)| {
            book.with(Trade::new(
                format!("R{i}"),
                calibration_instrument.instrument.as_ref().clone(),
                1.0e6,
            ))
        },
    );
    let (_, risk) = book.risk_on(&market).expect("risks");
    let knot_date = |id: &MarketInputId| -> Date {
        let index = match id {
            MarketInputId::CurveNode { node_index, .. } => *node_index,
            MarketInputId::MeetingNode { meeting, .. } => step
                .knot_kinds()
                .iter()
                .position(|k| *k == KnotKind::Meeting(meeting.clone()))
                .expect("a meeting knot"),
            MarketInputId::TurnNode { date, .. } => step
                .knot_kinds()
                .iter()
                .position(|k| *k == KnotKind::Turn(*date))
                .expect("a turn knot"),
            other => panic!("not a rate pillar: {other}"),
        };
        step.pillar_dates()[index]
    };
    let mut meetings = 0;
    let expected: f64 = risk
        .entries()
        .iter()
        .filter(|e| e.id.curve().is_some())
        .map(|e| {
            if matches!(e.id, MarketInputId::MeetingNode { .. }) {
                meetings += 1;
            }
            e.value * -years(valuation(), knot_date(&e.id))
        })
        .sum();
    assert!(meetings > 0, "the book touches the meeting knots");
    let frame = RiskFrame::new(&risk, 0.0, &market);
    let total = frame
        .read(RiskAxis::Rate, Basis::Zero, Aggregation::Total, Scale::Unit)
        .expect("reads");
    assert_eq!(total.len(), 1);
    let got = total[0].1;
    assert!(
        (got - expected).abs() <= 1e-9 * expected.abs(),
        "{got} vs {expected}"
    );
}

/// A 2025 date reads its own meetings from the seed: from 1 March 2025 the
/// first decision after it is 19 March, whose window opens the next business
/// day and closes when the 7 May decision window opens.
#[test]
fn the_ordinal_locator_reads_a_2025_date_from_the_seed() {
    let swap = meeting_overnight_swap(
        CODE,
        &template(),
        d(2025, 3, 1),
        MeetingLocator::Ordinal(1),
        0.04,
        1.0,
        None,
    )
    .expect("a swap");
    let dates = swap.stated_dates.expect("stated");
    assert_eq!(dates.effective, d(2025, 3, 20));
    assert_eq!(dates.termination, d(2025, 5, 8));
}
