//! The two inflation swaps: the index ratio they apply, and where it comes from.
//!
//! The load-bearing claim is not that either swap prices —
//! one discount factor and a ratio each — but that the ratio is the **linker's**
//! ratio, taken through the same observation, under the same lag, with the same
//! precedence of a published fixing over the curve. If the linker is right these
//! are right; if the linker is wrong these are wrong in the same direction, and
//! one fix serves all three. A second index-ratio implementation would be the
//! one nobody reconciles against the figures the linker is tied out to.
//!
//! The fixture is the linker's own market: valuation 2026-07-01, index nodes
//! `250·(1+g)^{i−½}` at each 1 January, linear levels, flat 4% discounting.
//!
//! # Oracle
//!
//! The index ratios these tests lean on are the ones `inflation_linked_bond`
//! pins: Helixio's own values, pinned to detect regressions.

use crate::common::pricing::npv;
use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::lagged_observation;
use helixrs::{
    AnyInstrument, CalibrationInstrument, CollateralSpec, Curve, DayCountFraction, FixingStore,
    Frequency, Inflation, InflationLinkedBond, LevelInterpolation, MarketContext,
    PiecewiseDiscount, PiecewiseInflation, Priceable, PricingError, PricingRiskFactors, Tolerance,
    YoyInflationSwap, ZeroCouponInflationSwap, calibrate_inflation_on,
};
use jiff::civil::Date;

const INDEX: &str = "USCPI";
const BASE: f64 = 250.0;
const LAG: u32 = 3;
const NOTIONAL: f64 = 10_000_000.0;

fn valuation() -> Date {
    d(2026, 7, 1)
}
fn maturity() -> Date {
    d(2031, 7, 1)
}

fn discount() -> Curve {
    let pillars: Vec<(Date, f64)> = (1..=12)
        .map(|i| {
            let date = d(2026 + i, 7, 1);
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-0.04 * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("well ordered"),
    )
}

fn inflation(growth: f64) -> Inflation {
    let nodes: Vec<(Date, f64)> = (0..14)
        .map(|i| {
            (
                d(2026 + i, 1, 1),
                BASE * (1.0 + growth).powf(f64::from(i) - 0.5),
            )
        })
        .collect();
    Inflation::Piecewise(
        PiecewiseInflation::new(
            valuation(),
            &nodes,
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("curve"),
    )
}

fn market(growth: f64, fixings: &[(Date, f64)]) -> MarketContext {
    let mut m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve(INDEX, Arc::new(inflation(growth)));
    if !fixings.is_empty() {
        let observations: Vec<(&str, Date, f64)> = fixings
            .iter()
            .map(|(date, level)| (INDEX, *date, *level))
            .collect();
        m = m.with_fixings(FixingStore::from_observations(&observations).expect("well formed"));
    }
    m
}

fn par_rate<P: Priceable<f64> + PricingRiskFactors>(product: &P, market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.par_rate(&resolved).expect("inverts")
}

fn zcis(base: Date, maturity: Date, rate: f64) -> ZeroCouponInflationSwap {
    ZeroCouponInflationSwap::new(usd(), INDEX, base, maturity, NOTIONAL, rate, LAG)
}

fn yoy(base: Date, maturity: Date, rate: f64) -> YoyInflationSwap {
    YoyInflationSwap::new(usd(), INDEX, base, maturity, NOTIONAL, rate, LAG)
}

/// The linker the swaps' ratios are checked against — the fixture's own bond.
fn linker() -> InflationLinkedBond {
    InflationLinkedBond::new(
        usd(),
        INDEX,
        BASE,
        0.01875,
        LAG,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
        d(2026, 1, 15),
        d(2036, 1, 15),
    )
    .expect("well formed")
}

// --- the swaps apply the linker's ratio ---------------------------------------

/// **The identity that makes this a consumer rather than a second engine.**
///
/// Both products read the index through one `observed_index_level`, so the
/// swap's ratio is *exactly* the quotient of the two levels the linker reads at
/// the same dates. Asserted on the levels, because that is where the claim
/// lives: the linker divides each by its base and the swap divides one by the
/// other, and those two orderings of the same three divisions differ in the last
/// bit. A tolerance on the *quotients* would hide a second observation path; an
/// equality on the *levels* cannot.
#[test]
fn the_swaps_ratio_is_the_linkers_ratio_between_the_same_dates() {
    let bond = linker();
    let m = market(0.02, &[]);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");

    for (base, end) in [
        (d(2027, 7, 1), d(2031, 7, 1)),
        (d(2026, 7, 1), d(2028, 1, 1)),
        (d(2029, 3, 15), d(2034, 3, 15)),
    ] {
        let swap = zcis(base, end, 0.02);
        let swap_view = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");

        // The same two levels the linker's own ratios are built from.
        let opening = resolved
            .observed_index_level(INDEX, LAG, base, "a test")
            .expect("a level");
        let closing = resolved
            .observed_index_level(INDEX, LAG, end, "a test")
            .expect("a level");
        assert_eq!(
            swap.index_ratio(&swap_view).expect("ratio"),
            closing / opening,
            "{base} → {end}: the swap's ratio is not the two observed levels"
        );
        // That the *linker* reads these same levels is asserted where it can be
        // exact — `inflation_linked_bond.rs`, against the recorded ratios.
        // Multiplying its ratio back by the base to compare here would be this
        // test's own rounding, not the code's.
        //
        // What is left is that the two quotients agree to within the differing
        // division order, which is all that ordering can cost.
        let theirs = bond.index_ratio(&resolved, end).expect("ratio")
            / bond.index_ratio(&resolved, base).expect("ratio");
        let ours = swap.index_ratio(&swap_view).expect("ratio");
        assert!(
            (ours - theirs).abs() <= 4.0 * f64::EPSILON * ours.abs(),
            "{base} → {end}: {ours} vs {theirs} is more than a rounding apart"
        );
    }
}

/// A published fixing displaces the curve for a swap on the rule it displaces it
/// for a linker: at the **lagged** observation, and nowhere else. The print is
/// the opening level of a seasoned swap — the only observation a market as of
/// the valuation date can have seen printed. Without it there is no level to
/// read, and the oracle for that is the refusal naming the index and the date.
#[test]
fn a_published_fixing_displaces_the_curve_for_a_swap_as_it_does_for_a_linker() {
    let base = d(2026, 1, 15);
    let end = maturity();
    let observation = lagged_observation(base, LAG);
    assert!(
        observation <= valuation(),
        "the print must be published by the valuation date"
    );
    let printed = 300.0;

    let with_print = market(0.02, &[(observation, printed)]);
    let with_another = market(0.02, &[(observation, printed + 10.0)]);

    let swap = zcis(base, end, 0.02);
    assert!(
        (npv(&swap, &with_print) - npv(&swap, &with_another)).abs() > 1.0,
        "the print at the lagged observation did not reach the swap"
    );

    // The observation falls before the curve's first node, so it is history
    // the curve does not hold: without the print the swap is refused by name
    // rather than valued on the first node held flat.
    let clean = market(0.02, &[]);
    let lifted = clean.lift::<f64>();
    let view = clean.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    assert!(
        matches!(
            swap.npv(&resolved),
            Err(helixrs::PricingError::MarketData(
                helixrs::MarketDataError::MissingFixing { ref index, date }
            )) if **index == *INDEX && date == observation
        ),
        "a missing historical print was not reported"
    );

    // The denominator *is* the print, read off the ratio rather than inferred
    // from the value — and the numerator is untouched.
    let lifted = with_print.lift::<f64>();
    let view = with_print.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    let closing = resolved
        .observed_index_level(INDEX, LAG, end, "a test")
        .expect("a level");
    assert_eq!(
        resolved
            .observed_index_level(INDEX, LAG, base, "a test")
            .expect("a level"),
        printed,
        "the print did not displace the curve at the observation"
    );
    assert_eq!(
        swap.index_ratio(&resolved).expect("ratio"),
        closing / printed,
        "the print did not become the ratio's denominator"
    );

    // The linker reaches the same print at the same date, which is the rule
    // being shared rather than merely the number agreeing.
    let bond = linker();
    let bond_view = view
        .resolve(&bond.risk_factors().expect("declares"))
        .expect("resolves");
    assert_eq!(
        bond.index_ratio(&bond_view, base).expect("ratio") * BASE,
        printed
    );

    // A print at a date that is nobody's lagged observation changes nothing.
    let elsewhere = market(0.02, &[(observation, printed), (d(2026, 2, 17), printed)]);
    assert_eq!(
        npv(&swap, &elsewhere),
        npv(&swap, &with_print),
        "a print away from the observation leaked into the swap"
    );
}

// --- the seam -----------------------------------------------------------------

#[test]
fn a_missing_inflation_curve_names_its_index() {
    let bare = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()));
    let lifted = bare.lift::<f64>();
    let view = bare.view(&lifted).expect("layout");
    for factors in [
        zcis(d(2027, 7, 1), maturity(), 0.02)
            .risk_factors()
            .expect("declares"),
        yoy(d(2027, 7, 1), maturity(), 0.02)
            .risk_factors()
            .expect("declares"),
    ] {
        let Err(err) = view.resolve(&factors) else {
            panic!("a market without the inflation curve must not resolve")
        };
        match err {
            PricingError::MissingCurve { key, .. } => assert!(key.contains(INDEX), "{key}"),
            other => panic!("wrong error: {other}"),
        }
    }
}

// --- structure ----------------------------------------------------------------

#[test]
fn the_zero_coupon_swap_pays_once_and_the_year_on_year_pays_annually() {
    let base = d(2026, 7, 1);
    let zc = zcis(base, maturity(), 0.02);
    assert_eq!(
        AnyInstrument::ZeroCouponInflationSwap(Box::new(zc.clone())).final_payment_date(),
        Some(maturity()),
        "both sides settle on the one date"
    );

    let annual = yoy(base, maturity(), 0.02);
    let periods = annual.periods();
    assert_eq!(periods.len(), 5, "five annual periods over five years");
    for (start, end, tau) in &periods {
        assert!(
            (*tau - 1.0).abs() < 0.01,
            "{start} → {end} is not about a year: {tau}"
        );
    }
    assert_eq!(periods[0].0, base);
    assert_eq!(periods[4].1, maturity());
    assert_eq!(
        AnyInstrument::YoyInflationSwap(Box::new(annual)).final_payment_date(),
        Some(maturity())
    );
}

/// A stub is a genuine period, not a discarded one: a maturity that is not a
/// whole number of years still carries its last, short period.
#[test]
fn a_short_final_period_is_carried_rather_than_dropped() {
    let annual = yoy(d(2026, 7, 1), d(2030, 1, 1), 0.02);
    let periods = annual.periods();
    assert_eq!(periods.len(), 4);
    assert_eq!(periods[3].1, d(2030, 1, 1));
    assert!(periods[3].2 < 0.6, "the final period is the stub");
}

// --- par ----------------------------------------------------------------------

/// At its own par rate a swap is worth nothing, and struck away from it the
/// sign follows the side.
#[test]
fn a_swap_at_its_par_rate_is_worthless_and_the_sign_follows_the_side() {
    let m = market(0.02, &[]);
    let base = d(2026, 7, 1);

    let seed = zcis(base, maturity(), 0.0);
    let par = par_rate(&seed, &m);
    assert!(par > 0.0 && par < 0.10, "a plausible breakeven: {par}");
    let at_par = zcis(base, maturity(), par);
    assert!(
        npv(&at_par, &m).abs() < 1e-6,
        "a zero-coupon swap at par: {}",
        npv(&at_par, &m)
    );
    // A payer of a rate below breakeven receives more inflation than it pays.
    assert!(npv(&zcis(base, maturity(), par - 0.005), &m) > 0.0);
    assert!(npv(&zcis(base, maturity(), par + 0.005), &m) < 0.0);
    assert!(
        npv(
            &zcis(base, maturity(), par - 0.005).with_receives(helixrs::InflationReceives::Fixed),
            &m
        ) < 0.0
    );

    let seed = yoy(base, maturity(), 0.0);
    let par = par_rate(&seed, &m);
    assert!(par > 0.0 && par < 0.10, "a plausible YoY breakeven: {par}");
    let at_par = yoy(base, maturity(), par);
    assert!(
        npv(&at_par, &m).abs() < 1e-6,
        "a year-on-year swap at par: {}",
        npv(&at_par, &m)
    );
    assert!(npv(&yoy(base, maturity(), par - 0.005), &m) > 0.0);
    assert!(npv(&yoy(base, maturity(), par + 0.005), &m) < 0.0);
    assert!(
        npv(
            &yoy(base, maturity(), par - 0.005).with_receives(helixrs::InflationReceives::Fixed),
            &m
        ) < 0.0
    );
}

/// Under a flat index the breakeven is zero on both shapes — the one case where
/// the answer is known without the fixture's arithmetic.
#[test]
fn a_flat_index_breaks_even_at_zero() {
    let m = market(0.0, &[]);
    let base = d(2027, 1, 1);
    // The fixture's nodes are `BASE·(1+g)^{i−½}`, so at g = 0 every level is
    // `BASE` and every ratio is one.
    assert!(par_rate(&zcis(base, d(2032, 1, 1), 0.0), &m).abs() < 1e-12);
    assert!(par_rate(&yoy(base, d(2032, 1, 1), 0.0), &m).abs() < 1e-12);
}

// --- the ladder ---------------------------------------------------------------

/// **An inflation curve built from the instruments it is quoted in.**
///
/// The pillar is each calibration instrument's *lagged observation*, not its maturity: a swap
/// maturing in `n` years reads the index three months earlier, so noding at the
/// maturity would put every calibration instrument's own pillar beyond the level it reads. That is
/// the caller's choice, and this is the ladder making it.
#[test]
fn an_inflation_ladder_reprices_every_calibration_instrument_to_zero() {
    let base = d(2026, 7, 1);
    // The base observation is in the past and printed, as a real trade's is.
    let base_observation = lagged_observation(base, LAG);
    let fixings = FixingStore::from_observations(&[(INDEX, base_observation, BASE)])
        .expect("one observation");

    let quotes = [
        (d(2028, 7, 1), 0.0210),
        (d(2029, 7, 1), 0.0225),
        (d(2031, 7, 1), 0.0240),
        (d(2034, 7, 1), 0.0250),
    ];
    let calibration_instruments: Vec<CalibrationInstrument> = quotes
        .iter()
        .map(|(maturity, quote)| {
            CalibrationInstrument::par(
                lagged_observation(*maturity, LAG),
                AnyInstrument::ZeroCouponInflationSwap(Box::new(zcis(base, *maturity, *quote))),
                *quote,
            )
        })
        .collect();

    let fitted = calibrate_inflation_on(
        &helixrs::MarketContext::new(valuation()).with_fixings(fixings.clone()),
        &calibration_instruments,
        &discount(),
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("the ladder solves");

    assert_eq!(fitted.solves.len(), calibration_instruments.len());
    for solve in &fitted.solves {
        assert!(
            solve.residual.abs() <= Tolerance::default().residual,
            "pillar {} finished at {}",
            solve.pillar,
            solve.residual
        );
    }

    // And the curve reprices its own ladder, through the ordinary market seam
    // rather than through the solver's private view.
    let solved = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve(INDEX, Arc::new(Inflation::Piecewise(fitted.curve.clone())))
        .with_fixings(fixings.clone());
    for (maturity, quote) in quotes {
        let swap = zcis(base, maturity, quote);
        assert!(
            npv(&swap, &solved).abs() < 1e-4,
            "the {maturity} calibration instrument reprices to {}",
            npv(&swap, &solved)
        );
        assert!(
            (par_rate(&swap, &solved) - quote).abs() < 1e-10,
            "the {maturity} calibration instrument's par rate is not its quote"
        );
    }

    // The solved levels rise: the quotes are all positive breakevens.
    let levels: Vec<f64> = fitted.curve.parameters().to_vec();
    for pair in levels.windows(2) {
        assert!(pair[1] > pair[0], "the solved levels are not increasing");
    }
    assert!(levels[0] > BASE, "a positive breakeven raises the index");
}

/// A ladder whose pillars do not increase is refused before any solving, and a
/// calibration instrument the pillar cannot move is refused rather than stepped on.
#[test]
fn a_malformed_inflation_ladder_is_refused_by_name() {
    let base = d(2026, 7, 1);
    let fixings = FixingStore::from_observations(&[(INDEX, lagged_observation(base, LAG), BASE)])
        .expect("one observation");
    let out_of_order = vec![
        CalibrationInstrument::par(
            d(2031, 4, 1),
            AnyInstrument::ZeroCouponInflationSwap(Box::new(zcis(base, d(2031, 7, 1), 0.024))),
            0.024,
        ),
        CalibrationInstrument::par(
            d(2029, 4, 1),
            AnyInstrument::ZeroCouponInflationSwap(Box::new(zcis(base, d(2029, 7, 1), 0.0225))),
            0.0225,
        ),
    ];
    let err = calibrate_inflation_on(
        &helixrs::MarketContext::new(valuation()).with_fixings(fixings.clone()),
        &out_of_order,
        &discount(),
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions::default(),
    )
    .expect_err("descending pillars must be refused");
    assert!(
        format!("{err}").contains("increase"),
        "the refusal does not name the ordering: {err}"
    );
}

/// The zero-coupon swap tables its two payments at maturity, fixed then
/// indexed, and their `pv`s are its value; a matured
/// swap tables nothing.
#[test]
fn the_zero_coupon_swap_tables_both_payments() {
    let m = market(0.025, &[]);
    let swap = zcis(valuation(), maturity(), 0.02);
    let instrument = helixrs::AnyInstrument::ZeroCouponInflationSwap(Box::new(swap.clone()));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    let table = helixrs::instrument_cashflow_records(&instrument, &resolved).expect("a table");
    let column = |c: &str| {
        table
            .iter()
            .find(|(n, _)| *n == c)
            .map(|(_, v)| v.clone())
            .expect("a column")
    };
    let text = |c: &str| match column(c) {
        helixrs::Column::Text(v) => v,
        _ => panic!("{c} is not text"),
    };
    let numbers = |c: &str| match column(c) {
        helixrs::Column::Number(v) => v,
        _ => panic!("{c} is not a number"),
    };
    assert_eq!(text("kind"), ["Fixed", "Indexed"]);
    assert_eq!(text("direction"), ["pay", "receive"]);
    assert_eq!(text("index"), ["", INDEX]);
    assert_eq!(numbers("leg"), [0.0, 1.0]);
    assert!((numbers("amount")[0] - swap.fixed_amount(0.02)).abs() < 1e-9);
    let total: f64 = numbers("pv").iter().sum();
    let value = npv(&swap, &m);
    assert!(
        (total - value).abs() <= 1e-9 * NOTIONAL,
        "{total} against {value}"
    );
    assert!(value.abs() > 0.0);
}

/// A ladder noded at each lagged fixing period's **first day** —
/// the last date the calibration instrument reads — under an interpolating index: a swap maturing
/// mid-month reads the next month too, past its own node, so the ladder has
/// to re-solve its calibration instruments on the finished curve. It does, and every calibration instrument
/// reprices.
#[test]
fn a_ladder_noded_at_the_periods_first_day_reprices_under_an_interpolating_index() {
    let index = "US-CPI-U";
    let base = d(2026, 7, 15);
    let first_of = |date: Date| date.first_of_month();
    // The base reads April and May 2026, both printed.
    let april = first_of(lagged_observation(base, LAG));
    let may = d(2026, 5, 1);
    let fixings =
        FixingStore::from_observations(&[(index, april, BASE), (index, may, BASE * 1.002)])
            .expect("two observations");
    let quotes = [
        (d(2028, 7, 15), 0.0210),
        (d(2029, 7, 15), 0.0225),
        (d(2031, 7, 15), 0.0240),
        (d(2034, 7, 15), 0.0250),
    ];
    let swap = |maturity: Date, quote: f64| {
        ZeroCouponInflationSwap::new(usd(), index, base, maturity, NOTIONAL, quote, LAG)
    };
    let calibration_instruments: Vec<CalibrationInstrument> = quotes
        .iter()
        .map(|(maturity, quote)| {
            CalibrationInstrument::par(
                first_of(lagged_observation(*maturity, LAG)),
                AnyInstrument::ZeroCouponInflationSwap(Box::new(swap(*maturity, *quote))),
                *quote,
            )
        })
        .collect();
    let fitted = calibrate_inflation_on(
        &helixrs::MarketContext::new(valuation()).with_fixings(fixings.clone()),
        &calibration_instruments,
        &discount(),
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
        &helixrs::CalibrationOptions { tolerance: // A par ladder at a real notional scales the residual tolerance to

        // its money, as `CalibrationInstrument::money_scale` says.

        Tolerance {
            residual: 1e-12 * NOTIONAL,
            ..Tolerance::default()
        }, ..Default::default() },
    )
    .expect("the ladder settles");
    let solved = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve(index, Arc::new(Inflation::Piecewise(fitted.curve.clone())))
        .with_fixings(fixings);
    for (maturity, quote) in quotes {
        let value = npv(&swap(maturity, quote), &solved);
        assert!(
            value.abs() < 1e-4,
            "the {maturity} calibration instrument reprices to {value}"
        );
    }
}

/// A swap whose maturity is not after its base date, or whose notional or
/// fixed rate is not finite, is refused by its value and its par rate naming
/// the product and the term; a well-formed swap still values.
#[test]
fn a_degenerate_swap_is_refused_by_name() {
    let m = market(0.02, &[]);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let well_formed = zcis(valuation(), maturity(), 0.02);
    let resolved = view
        .resolve(&well_formed.risk_factors().expect("declares"))
        .expect("resolves");
    let refused = |result: Result<f64, helixrs::PricingError>, product: &str, term: &str| {
        let e = result.expect_err("refused").to_string();
        assert!(e.contains(product) && e.contains(term), "{e}");
    };
    let backwards = zcis(maturity(), valuation(), 0.02);
    refused(
        backwards.npv(&resolved),
        "ZeroCouponInflationSwap",
        "not after its base date",
    );
    refused(
        backwards.par_rate(&resolved),
        "ZeroCouponInflationSwap",
        "not after its base date",
    );
    let flat = yoy(valuation(), valuation(), 0.02);
    refused(
        flat.npv(&resolved),
        "YoyInflationSwap",
        "not after its base date",
    );
    let nan = yoy(valuation(), maturity(), f64::NAN);
    refused(nan.npv(&resolved), "YoyInflationSwap", "fixed rate is NaN");
    let infinite = ZeroCouponInflationSwap::new(
        usd(),
        INDEX,
        valuation(),
        maturity(),
        f64::INFINITY,
        0.02,
        LAG,
    );
    refused(
        infinite.par_rate(&resolved),
        "ZeroCouponInflationSwap",
        "notional is inf",
    );
    assert!(npv(&well_formed, &m).is_finite());
}

/// A year-on-year swap states its own in-month interpolation, as the
/// zero-coupon swap does: on a registered index the two conventions value a
/// mid-month swap apart, and stating none reads the registered one, which is
/// one of them.
#[test]
fn a_year_on_year_swap_states_its_own_interpolation() {
    use helixrs::IndexInterpolation;
    let index = "US-CPI-U";
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_inflation_curve(index, Arc::new(inflation(0.02)));
    let plain = YoyInflationSwap::new(
        usd(),
        index,
        d(2026, 7, 16),
        d(2031, 7, 16),
        NOTIONAL,
        0.02,
        LAG,
    );
    let month = npv(
        &plain.clone().with_interpolation(IndexInterpolation::Month),
        &m,
    );
    let daily = npv(
        &plain
            .clone()
            .with_interpolation(IndexInterpolation::Interpolated),
        &m,
    );
    let registered = npv(&plain, &m);
    assert_ne!(month, daily);
    assert!(registered == month || registered == daily);
}

/// A zero-coupon swap based on June 2026 observes March 2026 at its base, a
/// month the index printed before the store's May print. The store holds
/// February and May and not March, so the base is refused by name rather than
/// read off the curve.
#[test]
fn a_zero_coupon_swap_refuses_a_missing_base_print_by_name() {
    let m = market(0.02, &[(d(2026, 2, 1), 240.0), (d(2026, 5, 1), 241.0)]);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let swap = zcis(d(2026, 6, 1), maturity(), 0.02);
    let resolved = view
        .resolve(&swap.risk_factors().expect("declares"))
        .expect("resolves");
    match swap.npv(&resolved) {
        Err(PricingError::MarketData(helixrs::MarketDataError::MissingFixing { index, date })) => {
            assert_eq!(&*index, INDEX);
            assert_eq!(date, d(2026, 3, 1));
        }
        other => panic!("expected a refusal naming USCPI 2026-03-01, got {other:?}"),
    }
}
