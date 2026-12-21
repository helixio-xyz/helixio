//! The calibration Jacobian, verified against the calibration itself.
//!
//! `∂z/∂q` claims that moving calibration instrument `j`'s quote by one unit moves pillar `i`'s
//! parameter by `jacobian[i][j]`. The only honest check of that claim is to
//! move the quote, run the whole ladder again, and compare — which is what this
//! file does, for every calibration instrument of both the self-discounting and the dual-curve
//! form.
//!
//! The comparison is against a **central** difference, so the two agree to the
//! order that separates a derivative from a difference rather than exactly.

use crate::common::{d, valuation};
use std::sync::Arc;

use helixrs::{
    AnyInstrument, AnyTemplate, CalibrationInstrument, Curve, CurveId, DayCountFraction,
    FixingStore, FxRates, Interpolation, MarketInputId, MoneyMarketDirection, MoneyMarketKind,
    Period, PeriodUnit, calibrate_on, calibrate_with_on, spot_effective_date,
    swap_builder_on_index,
};

use helixrs::market::store::PinnedCurve;

use helixrs::statics::templates::registry;

use helixrs::{CollateralSpec, MarketContext, MoneyMarket};

const NOTIONAL: f64 = 10_000_000.0;
const ESTR: [f64; 4] = [0.0230, 0.0245, 0.0262, 0.0280];
const EURIBOR_3M: [f64; 4] = [0.0255, 0.0272, 0.0291, 0.0311];
const TENORS: [i32; 4] = [1, 2, 5, 10];

fn ladder(index: &str, template: &str, quotes: &[f64; 4]) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("a registered template")
    {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    TENORS
        .iter()
        .zip(quotes.iter())
        .map(|(years, quote)| {
            let termination =
                calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
            let swap = swap_builder_on_index(spot, termination, index)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            let pillar = swap.final_payment_date().expect("a dated swap");
            CalibrationInstrument::par(pillar, swap, *quote)
        })
        .collect()
}

/// `quotes` with entry `j` moved by `bump`.
fn moved(quotes: &[f64; 4], j: usize, bump: f64) -> [f64; 4] {
    let mut out = *quotes;
    out[j] += bump;
    out
}

/// Every column of `∂z/∂q` reproduces what moving that calibration instrument's quote does to the
/// solved pillars.
#[test]
fn every_jacobian_column_matches_a_re_calibration() {
    let market = helixrs::MarketContext::new(valuation());
    let options = helixrs::CalibrationOptions::default();
    // One basis point: small enough that the second order is negligible against
    // the tolerance below, large enough to stay far above the solve's own noise.
    let h = 1e-4;

    // (a) The self-discounting ESTR ladder.
    let estr = ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR);
    let base = calibrate_on(&market, &estr, &options).expect("solves");
    let disc = Curve::Piecewise(base.curve.clone());

    // (b) The EURIBOR-3M ladder against it — the form whose 5Y calibration instrument reads past
    //     its own pillar, so the Jacobian is not triangular.
    let e3m = ladder("EUR-EURIBOR-3M", "EUR-EURIBOR-3M-IRS", &EURIBOR_3M);
    let proj = calibrate_with_on(&market, &e3m, &disc, &options).expect("solves");

    for (name, solved, quotes, index, template, discount) in [
        (
            "ESTR self-discounting",
            &base,
            &ESTR,
            "EUR-ESTR",
            "EUR-ESTR-OIS",
            None,
        ),
        (
            "EURIBOR-3M dual-curve",
            &proj,
            &EURIBOR_3M,
            "EUR-EURIBOR-3M",
            "EUR-EURIBOR-3M-IRS",
            Some(&disc),
        ),
    ] {
        let jacobian = solved
            .provenance
            .ladder()
            .expect("a recording scheme reports one")
            .jacobian();
        let n = solved.curve.parameters().len();
        assert_eq!(jacobian.len(), n, "{name}: one row per pillar");
        assert!(
            jacobian.iter().all(|row| row.len() == n),
            "{name}: one column per calibration instrument"
        );

        for j in 0..n {
            let solve = |qs: &[f64; 4]| {
                let calibration_instruments = ladder(index, template, qs);
                match discount {
                    None => calibrate_on(&market, &calibration_instruments, &options),
                    Some(disc) => {
                        calibrate_with_on(&market, &calibration_instruments, disc, &options)
                    }
                }
                .expect("solves")
                .curve
                .parameters()
                .to_vec()
            };
            let up = solve(&moved(quotes, j, h));
            let down = solve(&moved(quotes, j, -h));

            for (i, row) in jacobian.iter().enumerate().take(n) {
                let difference = (up[i] - down[i]) / (2.0 * h);
                let analytic = row[j];
                // Relative where the entry has magnitude, absolute where it is
                // a structural zero (a pillar the calibration instrument cannot reach).
                let scale = analytic.abs().max(difference.abs()).max(1e-6);
                assert!(
                    (analytic - difference).abs() <= 1e-5 * scale,
                    "{name}: ∂z[{i}]/∂q[{j}] is {analytic:e}, re-calibration says {difference:e}"
                );
            }
        }
    }
}

/// `quotes` over `tenors`, one par calibration instrument per pair — the fixture above at any
/// width, so the upstream block can be checked on both engine routes.
fn ladder_over(
    index: &str,
    template: &str,
    tenors: &[i32],
    quotes: &[f64],
) -> Vec<CalibrationInstrument> {
    let (spot_lag, calendar, bdc) = match registry::lookup(template).expect("a registered template")
    {
        AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        AnyTemplate::Vanilla(t) => (t.spot_lag, t.calendar, t.business_day_convention),
        _ => panic!("a swap template"),
    };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    tenors
        .iter()
        .zip(quotes)
        .map(|(years, quote)| {
            let termination =
                calendar.advance(spot, Period::new(*years, PeriodUnit::Year), bdc, false);
            let swap = swap_builder_on_index(spot, termination, index)
                .expect("a registered index")
                .with_notional(NOTIONAL)
                .with_fixed_rate(*quote)
                .build()
                .expect("well specified");
            CalibrationInstrument::par(
                swap.final_payment_date().expect("a dated swap"),
                swap,
                *quote,
            )
        })
        .collect()
}

/// The dependency block of a projection solved over a discount reproduces
/// what moving a **discount** quote does to the projection's pillars, once
/// the discount is re-solved and the projection re-solved over it.
///
/// Run at four and at nine discount pillars, so the block is built by the
/// eight-lane engine and by the reverse engine in turn — the route is chosen
/// on the upstream's width, not the ladder's.
#[test]
fn every_upstream_column_matches_a_re_calibration_through_both_solves() {
    let market = helixrs::MarketContext::new(valuation());
    let options = helixrs::CalibrationOptions::default();
    let h = 1e-4;
    let e3m_tenors = [1, 2, 5, 10];
    let e3m_quotes = [0.0255, 0.0272, 0.0291, 0.0311];

    for (name, estr_tenors, estr_quotes) in [
        (
            "lanes",
            vec![1, 2, 5, 10],
            vec![0.0230, 0.0245, 0.0262, 0.0280],
        ),
        (
            "reverse",
            vec![1, 2, 3, 4, 5, 6, 7, 10, 15],
            vec![
                0.0230, 0.0240, 0.0245, 0.0250, 0.0262, 0.0268, 0.0272, 0.0280, 0.0290,
            ],
        ),
    ] {
        // The projection over the discount, the discount's ladder handed in,
        // so the solve can compose through it.
        let solve_both = |estr_q: &[f64]| {
            let base = calibrate_on(
                &market,
                &ladder_over("EUR-ESTR", "EUR-ESTR-OIS", &estr_tenors, estr_q),
                &options,
            )
            .expect("solves");
            let disc = Curve::Piecewise(base.curve.clone());
            let disc_ladder = Arc::new(
                base.provenance
                    .ladder()
                    .expect("a recording scheme reports one")
                    .clone(),
            );
            let proj = calibrate_with_on(
                &market,
                &ladder_over(
                    "EUR-EURIBOR-3M",
                    "EUR-EURIBOR-3M-IRS",
                    &e3m_tenors,
                    &e3m_quotes,
                ),
                helixrs::Upstream {
                    curve: &disc,
                    ladder: Some(&disc_ladder),
                },
                &options,
            )
            .expect("solves");
            (proj, disc_ladder)
        };
        let (proj, disc_ladder) = solve_both(&estr_quotes);
        let ladder = proj.provenance.ladder().expect("a ladder");
        assert_eq!(ladder.dependencies().len(), 1, "{name}: one upstream");
        let dependency = &ladder.dependencies()[0];
        assert!(
            Arc::ptr_eq(
                dependency.ladder().expect("the discount's ladder"),
                &disc_ladder
            ),
            "{name}: the columns are on the discount's own ladder"
        );
        let block = dependency.block();
        assert_eq!(
            block.len(),
            e3m_tenors.len(),
            "{name}: one row per projection pillar"
        );
        assert!(
            block.iter().all(|row| row.len() == estr_tenors.len()),
            "{name}: one column per discount calibration instrument"
        );

        for j in 0..estr_tenors.len() {
            let mut up_q = estr_quotes.clone();
            up_q[j] += h;
            let mut down_q = estr_quotes.clone();
            down_q[j] -= h;
            let up = solve_both(&up_q).0.curve.parameters().to_vec();
            let down = solve_both(&down_q).0.curve.parameters().to_vec();
            for (i, row) in block.iter().enumerate() {
                let difference = (up[i] - down[i]) / (2.0 * h);
                let analytic = row[j];
                let scale = analytic.abs().max(difference.abs()).max(1e-6);
                assert!(
                    (analytic - difference).abs() <= 1e-5 * scale,
                    "{name}: ∂z_proj[{i}]/∂q_estr[{j}] is {analytic:e}, re-calibration says \
                     {difference:e}"
                );
            }
        }
    }
}

/// A calibration instrument whose declared quote is not the one its instrument reprices at is
/// refused by name — the column would otherwise be scaled by the wrong number,
/// which is the failure a par ladder is least able to reveal.
#[test]
fn a_calibration_instrument_that_misdeclares_its_quote_is_named() {
    let mut calibration_instruments = ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR);
    calibration_instruments[2].quote += 0.01;
    let err = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect_err("the declared quote is not the swap's own");
    match err {
        helixrs::CalibrationError::QuoteMismatch { pillar, .. } => assert_eq!(pillar, 2),
        other => panic!("wrong error: {other}"),
    }
}

/// A pillar its own calibration instrument's quote cannot move is named as that, whatever the
/// solve happened to leave in the residual.
///
/// `forwardflat` parameterises a segment from its left-hand node, so a calibration instrument
/// noded at its final payment date — the placement any payment lag produces —
/// has its whole accrual governed by the pillar to its left: the discount
/// factor at the accrual end is bit-identical while the node ranges over nine
/// orders of magnitude. A single-coupon calibration instrument's par rate is then **exactly**
/// deaf to its own node, because the one payment discount factor cancels out of
/// the ratio.
///
/// The residual is not deaf, which is what makes this worth a test. The payment
/// date *is* the node, so `npv = df(pay) · c` responds, and the solve converges
/// by driving that factor to nothing — `newton_pillar`'s slope guard never
/// fires and the ladder is declared solved on a curve whose node is ~1e-14. The
/// identification therefore has to be read off the diagonal of `∂q/∂z`, and it
/// has to be read *before* the quote is checked: the quote such a calibration instrument reads
/// back is the published overnight fixing spread over its accrual — here
/// `0.0430/28` — a number that sends whoever chases it after a projection or
/// fixings bug that is not there.
#[test]
fn a_pillar_its_quote_cannot_move_is_named_insensitive() {
    let asof = d(2023, 1, 31);
    let overnight = 0.0430;
    let deposit = AnyInstrument::MoneyMarket(Box::new(MoneyMarket::over(
        MoneyMarketKind::Deposit,
        MoneyMarketDirection::Lend,
        "USD".parse().expect("a currency"),
        asof,
        d(2023, 2, 1),
        DayCountFraction::Act360,
        NOTIONAL,
        overnight,
    )));
    let quote = 0.036;
    let swap = swap_builder_on_index(asof, d(2023, 2, 28), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(quote)
        .build()
        .expect("well specified");
    let fixings =
        FixingStore::from_observations(&[("USD-SOFR", asof, overnight)]).expect("one observation");

    // The swap's own accrual ends 2023-02-28 and it pays two business days
    // later, so noding it at the payment date puts the node past the accrual.
    let noded_at = |pillar| {
        vec![
            CalibrationInstrument::par(d(2023, 2, 1), deposit.clone(), overnight),
            CalibrationInstrument::par(pillar, swap.clone(), quote),
        ]
    };
    let solve = |calibration_instruments: &[CalibrationInstrument], scheme| {
        calibrate_on(
            &helixrs::MarketContext::new(asof).with_fixings(fixings.clone()),
            calibration_instruments,
            &helixrs::CalibrationOptions {
                scheme,
                ..Default::default()
            },
        )
    };

    let err = solve(
        &noded_at(swap.final_payment_date().expect("a dated swap")),
        Interpolation::ForwardFlat,
    )
    .expect_err("a forward-flat segment cannot reach a node past its own accrual");
    match err {
        helixrs::CalibrationError::Insensitive { pillar, date } => {
            assert_eq!(pillar, 1);
            assert_eq!(date, d(2023, 3, 2));
        }
        other => panic!(
            "a deaf pillar must be named as one, not reported through whatever \
             residual the solve settled at: {other}"
        ),
    }

    // The same calibration instruments noded at the swap's maturity — where the segment does
    // reach its own node — calibrate under the same scheme. What is refused is
    // the node placement, not forward-flat and not the ladder.
    solve(&noded_at(d(2023, 2, 28)), Interpolation::ForwardFlat).expect(
        "a calibration instrument noded at its accrual end is identified under forward-flat",
    );
}

/// A curve serving two roles resolves each role's pillars through **one**
/// ladder, found under that role's own identity.
///
/// The two roles are distinct `CurveId`s from the start and the curve is
/// registered under both, so each role's pillars index straight into rows of
/// the ladder they share — no fold from one role's rows onto the other's.
#[test]
fn a_curve_under_two_roles_resolves_through_one_ladder() {
    let _fixings = FixingStore::new();
    let _fx = FxRates::new();
    let market = helixrs::MarketContext::new(valuation());
    let estr = ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR);
    let solved =
        calibrate_on(&market, &estr, &helixrs::CalibrationOptions::default()).expect("solves");
    let n = solved.curve.parameters().len();

    let curve = Arc::new(Curve::Piecewise(solved.curve.clone()));
    let provenance = Arc::new(
        solved
            .provenance
            .ladder()
            .expect("a recording scheme reports one")
            .clone(),
    );
    let market = MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency("EUR".parse().expect("a currency")),
            PinnedCurve::from(Arc::clone(&curve))
                .with_provenance(Arc::clone(&provenance))
                .expect("a matching ladder"),
        )
        .with_projection(
            "EUR-ESTR",
            PinnedCurve::from(Arc::clone(&curve))
                .with_provenance(Arc::clone(&provenance))
                .expect("a matching ladder"),
        );

    let discount = CurveId::Discount(CollateralSpec::Currency("EUR".parse().expect("a currency")));
    let projection = CurveId::Projection("EUR-ESTR".into());
    for node_index in 0..n {
        let of = |curve: &CurveId| {
            market
                .ladder_row(&MarketInputId::CurveNode {
                    curve: curve.clone(),
                    node_index,
                    date: solved
                        .provenance
                        .ladder()
                        .expect("a recording scheme reports one")
                        .entries()[node_index]
                        .maturity,
                })
                .expect("a pillar of a calibrated curve has a row")
        };
        let (via_discount, row_d) = of(&discount);
        let (via_projection, row_p) = of(&projection);

        // The row is the pillar's own index — no date matched, no role folded.
        assert_eq!(row_d, node_index);
        assert_eq!(row_p, node_index);
        // And it is one ladder, by pointer: two equal copies would answer the
        // same and still be the wrong thing, because the par columns they feed
        // would be different columns.
        assert!(Arc::ptr_eq(via_discount, via_projection));
    }
}

/// A pillar of a hand-pinned curve has no par basis, and says which curve.
#[test]
fn a_pillar_with_no_ladder_is_refused_by_name() {
    let estr = ladder("EUR-ESTR", "EUR-ESTR-OIS", &ESTR);
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &estr,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    // Pinned bare: the curve is the same, the ladder is not carried.
    let id = CurveId::Discount(CollateralSpec::Currency("EUR".parse().expect("a currency")));
    let market = MarketContext::new(valuation()).with_discount(
        CollateralSpec::Currency("EUR".parse().expect("a currency")),
        Arc::new(Curve::Piecewise(solved.curve.clone())),
    );
    let err = market
        .ladder_row(&MarketInputId::CurveNode {
            curve: id.clone(),
            node_index: 0,
            date: d(2027, 1, 6),
        })
        .expect_err("a hand-pinned curve has no ladder");
    match err {
        helixrs::RiskError::NoLadder { curve } => assert_eq!(curve, id),
        other => panic!("wrong error: {other}"),
    }
}

/// A step curve's meeting pillar occupies no row of any ladder, and is refused
/// as such rather than being folded onto a dated one.
#[test]
fn a_pillar_with_no_position_has_no_row() {
    let market = MarketContext::new(valuation());
    let err = market
        .ladder_row(&MarketInputId::TurnNode {
            curve: CurveId::Projection("EUR-ESTR".into()),
            date: d(2026, 12, 31),
        })
        .expect_err("a turn pillar carries no position in a parameter vector");
    assert!(matches!(err, helixrs::RiskError::NoLadderRow { .. }));
}
