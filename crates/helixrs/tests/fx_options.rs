//! FX options, verified: the surface as a lifted store with vega on its own
//! axis, the seam's surface declaration, Garman-Kohlhagen invariants, the
//! delta conventions, cross-mode identity, and the reference tie-outs.
//!
//! # The reference fixture
//!
//! Figures recorded at full precision: valuation
//! 2026-01-01, a EUR call / USD put on 1,000,000 EUR struck at 1.11, expiry
//! 2026-07-01 (τ = 181/365 = 0.4958904110), delivery 2026-07-06 (the spot rule
//! from expiry), spot 1.10, flat continuously compounded USD 4.5% and EUR 2.5%,
//! a flat 10% smile quoted under the **forward** delta convention. Recorded:
//! premium **31,111.5091** USD, delta **0.5205069938**, the put at
//! **29,871.9785**, `call − put` **1,239.5306** (1,268.2833 undiscounted), and
//! the delta-labelled strikes 1.16821698 / 1.11402704 / 1.06235080 of the
//! 25-delta call, the 50-delta call and the 25-delta put.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::{d, eur, usd};
use jiff::civil::Date;

use helixrs::{
    AnyInstrument, Book, CurrencyPair, DayCountFraction, DeltaConvention, DeltaQuote, FxForward,
    FxOption, FxRates, FxVolSmile, FxVolSurface, MarketInputId, RiskAxis, Strike, Trade,
};

use helixrs::market::risk::axis_of;

use helixrs::models::analytic::OptionKind;

use helixrs::qad::{Adjoint, FirstOrderForward, Tape};
use helixrs::{
    CollateralSpec, Curve, MarketContext, PiecewiseDiscount, Priceable, PricingError,
    PricingRiskFactors, YieldCurve,
};

fn pair() -> CurrencyPair {
    CurrencyPair::new(eur(), usd())
}

const NOTIONAL: f64 = 1_000_000.0;
const SPOT: f64 = 1.10;

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn expiry() -> Date {
    d(2026, 7, 1)
}
fn delivery() -> Date {
    d(2026, 7, 6)
}

fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 1, 1), d(2033, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("flat"))
}

/// The fixture's surface: two expiries, each the same smile from ATM / RR / BF.
fn surface(atm: f64, rr: f64, bf: f64) -> FxVolSurface {
    FxVolSurface::new(
        pair(),
        DeltaConvention::Fwd,
        valuation(),
        vec![
            (
                expiry(),
                FxVolSmile::from_quotes(atm, rr, bf).expect("well formed"),
            ),
            (
                d(2027, 1, 1),
                FxVolSmile::from_quotes(atm, rr, bf).expect("well formed"),
            ),
        ],
    )
    .expect("well formed")
}

fn market_with(vols: FxVolSurface, spot: f64) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency(usd()),
            std::sync::Arc::new(flat(0.045)),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            std::sync::Arc::new(flat(0.025)),
        )
        .with_fx_rates(FxRates::from_quotes(&[(pair(), spot)]).expect("well formed"))
        .with_fx_vols(vols)
}

fn market() -> MarketContext {
    market_with(surface(0.10, 0.0, 0.0), SPOT)
}

fn option(kind: OptionKind, strike: Strike) -> FxOption {
    FxOption::new(eur(), usd(), NOTIONAL, kind, expiry(), delivery(), strike)
}

fn npv(o: &FxOption, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&o.risk_factors().expect("declares"))
        .expect("resolves");
    o.npv(&resolved).expect("prices")
}

// --- the surface as a store ---------------------------------------------------

#[test]
fn node_vols_are_market_inputs_on_the_fx_vol_axis() {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let nodes: Vec<_> = view
        .input_ids()
        .into_iter()
        .filter(|id| matches!(id, MarketInputId::FxVolNode { .. }))
        .collect();
    assert_eq!(nodes.len(), 6, "two smiles of three nodes: {nodes:?}");
    for id in &nodes {
        assert_eq!(axis_of(id), Some(RiskAxis::FxVol));
        let MarketInputId::FxVolNode { pair: p, quote, .. } = id else {
            unreachable!()
        };
        assert_eq!(*p, pair());
        assert!(
            [
                DeltaQuote::Put(0.25),
                DeltaQuote::Atm,
                DeltaQuote::Call(0.25)
            ]
            .contains(quote),
            "{quote}"
        );
    }
    // The pnl layout guard sees them: an identical market diffs still.
    assert!(
        helixrs::market_diff(&m, &m)
            .expect("same layout")
            .is_still()
    );
}

#[test]
fn a_missing_surface_names_the_pair() {
    let no_vols = MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency(usd()),
            std::sync::Arc::new(flat(0.045)),
        )
        .with_discount(
            CollateralSpec::Currency(eur()),
            std::sync::Arc::new(flat(0.025)),
        )
        .with_fx_rates(FxRates::from_quotes(&[(pair(), SPOT)]).expect("well formed"));
    let lifted = no_vols.lift::<f64>();
    let view = no_vols.view(&lifted).expect("layout");
    let o = option(OptionKind::Call, Strike::Absolute(1.11));
    match view.resolve(&o.risk_factors().expect("declares")) {
        Err(PricingError::MissingVolSurface { pair: p }) => assert_eq!(p, "EUR/USD"),
        other => panic!("expected MissingVolSurface, got {other:?}"),
    }
}

/// A strike between two nodes reads exactly those two: vega lands on the
/// adjacent nodes and nowhere else on that smile.
#[test]
fn vega_flows_from_the_adjacent_nodes_only() {
    // A smile with a skew so the read is a genuine interpolation.
    let m = market_with(surface(0.10, 0.02, 0.004), SPOT);
    // Strike 1.13 sits between the ATM and the 25-delta call node strikes;
    // the test reads which two nodes carried vega rather than guess.
    let o = option(OptionKind::Call, Strike::Absolute(1.13));
    let book = Book::new()
        .with(Trade::new(
            "FXO-001",
            AnyInstrument::FxOption(o.clone()),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&m).expect("values and risks");
    let vol_rows: Vec<(DeltaQuote, f64)> = risk
        .entries()
        .iter()
        .filter_map(|e| match &e.id {
            MarketInputId::FxVolNode {
                expiry: ex, quote, ..
            } if *ex == expiry() => Some((*quote, e.value)),
            _ => None,
        })
        .collect();
    // The risk pass reports only inputs with a nonzero adjoint, so the
    // smile's third node — never read for this strike — has no row at all.
    let nonzero: Vec<DeltaQuote> = vol_rows
        .iter()
        .filter(|(_, v)| *v != 0.0)
        .map(|(q, _)| *q)
        .collect();
    assert_eq!(
        vol_rows.len(),
        2,
        "exactly two nodes were read: {vol_rows:?}"
    );
    assert_eq!(
        nonzero.len(),
        2,
        "exactly two adjacent nodes carry vega: {vol_rows:?}"
    );
    let order = [
        DeltaQuote::Put(0.25),
        DeltaQuote::Atm,
        DeltaQuote::Call(0.25),
    ];
    let place = |q: &DeltaQuote| order.iter().position(|o| o == q).expect("a node");
    assert!(
        nonzero.windows(2).all(|w| place(&w[1]) == place(&w[0]) + 1),
        "adjacent: {nonzero:?}"
    );
    for (_, v) in &vol_rows {
        assert!(*v >= 0.0, "an option is long its own vol");
    }
    // The other expiry's smile is untouched at this expiry (flat in time
    // beyond the end means the second smile does not enter at all here).
    let later: f64 = risk
        .entries()
        .iter()
        .filter(|e| matches!(&e.id, MarketInputId::FxVolNode { expiry: ex, .. } if *ex == d(2027, 1, 1)))
        .map(|e| e.value.abs())
        .sum();
    assert_eq!(later, 0.0);

    // And the AD vega on a node agrees with bumping that node.
    let target = nonzero[0];
    let ad = vol_rows
        .iter()
        .find(|(b, _)| *b == target)
        .map(|(_, v)| *v)
        .expect("row");
    let bump = |h: f64| -> f64 {
        let base_smile = FxVolSmile::from_quotes(0.10, 0.02, 0.004).expect("well formed");
        let nodes: Vec<(DeltaQuote, f64)> = base_smile
            .quotes()
            .iter()
            .zip(base_smile.vols())
            .map(|(q, v)| if *q == target { (*q, v + h) } else { (*q, *v) })
            .collect();
        let bumped = FxVolSurface::new(
            pair(),
            DeltaConvention::Fwd,
            valuation(),
            vec![
                (expiry(), FxVolSmile::new(&nodes).expect("well formed")),
                (d(2027, 1, 1), base_smile.clone()),
            ],
        )
        .expect("well formed");
        npv(&o, &market_with(bumped, SPOT))
    };
    let h = 1e-6;
    let fd = (bump(h) - bump(-h)) / (2.0 * h);
    assert!(
        (ad - fd).abs() <= 1e-4 * fd.abs().max(1.0),
        "AD vega {ad} vs bump {fd}"
    );
}

// --- the option --------------------------------------------------------------

#[test]
fn put_call_parity_and_the_zero_vol_limit() {
    let m = market();
    let call = npv(&option(OptionKind::Call, Strike::Absolute(1.11)), &m);
    let put = npv(&option(OptionKind::Put, Strike::Absolute(1.11)), &m);
    let usd_curve = flat(0.045);
    let eur_curve = flat(0.025);
    let df_q: f64 = usd_curve
        .view::<f64>()
        .discount(delivery())
        .expect("in range");
    let df_b: f64 = eur_curve
        .view::<f64>()
        .discount(delivery())
        .expect("in range");
    // The quote settles at spot: today's rate carries it through the two
    // curves, and parity runs from there.
    let settle = m.fx_settlement(pair()).expect("a dated quote");
    let df_at = |curve: &Curve, at: Date| curve.view::<f64>().discount(at).expect("in range");
    let today = SPOT * df_at(&usd_curve, settle) / df_at(&eur_curve, settle);
    let forward = today * df_b / df_q;
    let parity = NOTIONAL * df_q * (forward - 1.11);
    assert!(
        (call - put - parity).abs() < 1e-6,
        "{call} − {put} vs {parity}"
    );

    // Zero vol: intrinsic on the forward, discounted.
    let tiny = market_with(surface(1e-9, 0.0, 0.0), SPOT);
    let intrinsic = NOTIONAL * df_q * (forward - 1.11).max(0.0);
    let at_tiny = npv(&option(OptionKind::Call, Strike::Absolute(1.11)), &tiny);
    assert!(
        (at_tiny - intrinsic).abs() < 1e-3,
        "{at_tiny} vs intrinsic {intrinsic}"
    );
}

/// A delta label resolves to a strike whose delta is the label's.
#[test]
fn a_delta_label_reproduces_its_delta() {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    for (magnitude, kind) in [
        (0.25, OptionKind::Put),
        (0.25, OptionKind::Call),
        (0.5, OptionKind::Put),
    ] {
        let o = option(kind, Strike::AtDelta(magnitude));
        let resolved = view
            .resolve(&o.risk_factors().expect("declares"))
            .expect("resolves");
        let diag = o.diagnostics(&resolved).expect("diagnoses");
        // The label is the option's own delta, signed by its kind.
        let expected = kind.sign() * magnitude;
        assert!(
            (diag.delta - expected).abs() < 1e-9,
            "{magnitude} {kind:?}: delta {} vs {expected} at strike {}",
            diag.delta,
            diag.strike
        );
    }
}

#[test]
fn the_option_values_identically_in_every_mode() {
    let m = market();
    let o = option(OptionKind::Call, Strike::AtDelta(0.75));
    let factors = o.risk_factors().expect("declares");
    let passive: f64 = {
        let lifted = m.lift::<f64>();
        o.npv(
            &m.view(&lifted)
                .expect("layout")
                .resolve(&factors)
                .expect("resolves"),
        )
        .expect("prices")
    };
    let forward_mode: f64 = {
        let lifted = m.lift::<FirstOrderForward<f64>>();
        let out: FirstOrderForward<f64> = o
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    let reverse: f64 = {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut lifted = m.lift::<Adjoint<f64>>();
        lifted.register(&mut tape);
        let out: Adjoint<f64> = o
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    assert_eq!(passive, forward_mode);
    assert_eq!(passive, reverse);
}

// --- the reference fixture ----------------------------------------------------

#[test]
fn the_reference_figures_are_reproduced() {
    // The reference figures are for a spot of 1.10 **today**. The quote
    // settles at spot, so the pair is quoted such that its today rate is
    // 1.10: the settlement adjustment undone, the figures hold as printed.
    let dated = market();
    let settle = dated.fx_settlement(pair()).expect("a dated quote");
    let df_at = |z: f64, at: Date| flat(z).view::<f64>().discount(at).expect("in range");
    let m = market_with(
        surface(0.10, 0.0, 0.0),
        SPOT * df_at(0.025, settle) / df_at(0.045, settle),
    );
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");

    let call = option(OptionKind::Call, Strike::Absolute(1.11));
    let resolved = view
        .resolve(&call.risk_factors().expect("declares"))
        .expect("resolves");
    let premium: f64 = call.npv(&resolved).expect("prices");
    let diag = call.diagnostics(&resolved).expect("diagnoses");
    assert!(
        (premium - 31111.5091).abs() < 5e-5,
        "premium {premium} vs 31,111.5091"
    );
    assert!(
        (diag.delta - 0.5205069938).abs() < 5e-11,
        "delta {} vs 0.5205069938",
        diag.delta
    );
    assert!(
        (diag.expiry_years - 0.4958904110).abs() < 5e-11,
        "{}",
        diag.expiry_years
    );
    assert_eq!(diag.strike, 1.11);

    let put = npv(&option(OptionKind::Put, Strike::Absolute(1.11)), &m);
    assert!((put - 29871.9785).abs() < 5e-5, "put {put} vs 29,871.9785");
    assert!(
        (premium - put - 1239.5306).abs() < 1e-4,
        "call − put {}",
        premium - put
    );

    // The delta-labelled strikes: the 25-delta call, the 50-delta call —
    // which under the forward convention is the delta-neutral straddle's
    // strike — and the 25-delta put.
    for (magnitude, kind, reference) in [
        (0.25, OptionKind::Call, 1.16821698),
        (0.50, OptionKind::Call, 1.11402704),
        (0.25, OptionKind::Put, 1.06235080),
    ] {
        let o = option(kind, Strike::AtDelta(magnitude));
        let resolved = view
            .resolve(&o.risk_factors().expect("declares"))
            .expect("resolves");
        let diag = o.diagnostics(&resolved).expect("diagnoses");
        assert!(
            (diag.strike - reference).abs() < 5e-9,
            "{magnitude} {kind:?}: strike {} vs {reference}",
            diag.strike
        );
    }
}

/// From its expiry date until delivery an option is the exercised exchange at
/// the strike: the discounted intrinsic on the forward to delivery, read with
/// no vol, so the surface pricer and the flat-vol pricer agree. Expiring today
/// or two days ago, delivering ahead, a deep in-the-money call is the forward
/// at 0.90; an out-of-the-money one is worth nothing.
#[test]
fn an_expired_option_is_the_exercised_forward_until_delivery() {
    let m = market();
    for expiry in [valuation(), d(2025, 12, 30)] {
        let delivery = d(2026, 1, 5);
        let call = |strike: f64| {
            FxOption::new(
                eur(),
                usd(),
                NOTIONAL,
                OptionKind::Call,
                expiry,
                delivery,
                Strike::Absolute(strike),
            )
        };
        // The forward buying the notional at the strike for the same delivery.
        let exercised = FxForward::new(eur(), usd(), NOTIONAL, 0.90, delivery);
        let intrinsic = {
            let lifted = m.lift::<f64>();
            let view = m.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&exercised.risk_factors().expect("declares"))
                .expect("resolves");
            Priceable::<f64>::npv(&exercised, &resolved).expect("prices")
        };
        assert!(
            (npv(&call(0.90), &m) - intrinsic).abs() < 1e-6,
            "{expiry}: {} vs {intrinsic}",
            npv(&call(0.90), &m)
        );
        assert_eq!(npv(&call(1.30), &m), 0.0, "{expiry}");
        // The flat-vol pricer a strategy's implied-vol solve reads agrees.
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let o = call(0.90);
        let resolved = view
            .resolve(&o.risk_factors().expect("declares"))
            .expect("resolves");
        assert!((o.npv_at_vol(&resolved, 0.1).expect("prices") - intrinsic).abs() < 1e-6);
    }
}

/// A delivered option is worth nothing and asks no curve for a date behind it.
/// Reading the curves first would fail it with `BeforeReference`, so one
/// lapsed trade would fail a whole book.
#[test]
fn a_delivered_option_is_worth_nothing() {
    for delivery in [d(2025, 12, 31), valuation()] {
        let lapsed = FxOption::new(
            eur(),
            usd(),
            NOTIONAL,
            OptionKind::Call,
            d(2025, 12, 29),
            delivery,
            Strike::Absolute(0.90),
        );
        assert_eq!(npv(&lapsed, &market()), 0.0, "{delivery}");
        // The flat-vol pricer a strategy's implied-vol solve reads agrees.
        let m = market();
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&lapsed.risk_factors().expect("declares"))
            .expect("resolves");
        assert_eq!(
            lapsed.npv_at_vol(&resolved, 0.1).expect("prices"),
            0.0,
            "{delivery}"
        );
    }
}

/// A market-bound read is one call: the diagnostics through `priced` are the
/// ones the hand-resolved view gives.
#[test]
fn diagnostics_are_one_call_against_a_market() {
    let m = market();
    let o = option(OptionKind::Call, Strike::Absolute(1.11));
    let one_call = m
        .priced(&o.risk_factors().expect("declares"), |v| o.diagnostics(v))
        .expect("reads");
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&o.risk_factors().expect("declares"))
        .expect("resolves");
    assert_eq!(one_call, o.diagnostics(&resolved).expect("reads"));
}

#[test]
fn an_american_option_is_worth_at_least_the_european() {
    let m = market();
    for kind in [OptionKind::Call, OptionKind::Put] {
        let european = option(kind, Strike::Absolute(1.11));
        let american = european.clone().american();
        let (e, a) = (npv(&european, &m), npv(&american, &m));
        assert!(a >= e, "{kind:?}: {a} vs {e}");
        // USD at 4.5% against EUR at 2.5%: holding the USD put's proceeds
        // earns more than waiting, so exercising early has a value.
        if kind == OptionKind::Put {
            assert!(a > e + 1.0, "{a} vs {e}");
        }
    }
}

#[test]
fn recorded_exercise_is_an_exchange_even_after_spot_crosses_strike() {
    let mut call = option(OptionKind::Call, Strike::Absolute(1.12));
    call.expiry = valuation();
    let exercised = call.clone().with_exercise_decision(true).unwrap();
    let lapsed = call.with_exercise_decision(false).unwrap();
    for spot in [0.99, 1.20] {
        let m = market_with(surface(0.1, 0., 0.), spot);
        let forward = npv(&exercised, &m);
        assert_eq!(forward > 0., spot > 1.12);
        assert_eq!(npv(&lapsed, &m), 0.);
    }
}

#[test]
fn barrier_parity_and_hit_history_hold_with_and_without_smile() {
    use helixrs::FxBarrier;
    for kind in [OptionKind::Call, OptionKind::Put] {
        let vanilla = option(kind, Strike::Absolute(1.11));
        let m = market_with(surface(0.10, -0.01, 0.002), SPOT);
        for trade in [vanilla.clone(), vanilla.with_vanna_volga().unwrap()] {
            let plain = npv(&trade, &m);
            for (lower, upper) in [(Some(1.0), None), (None, Some(1.2)), (Some(1.), Some(1.2))] {
                let value = |knock_in, hit| {
                    npv(
                        &trade
                            .clone()
                            .with_fx_barrier(FxBarrier {
                                lower,
                                upper,
                                action: if knock_in {
                                    helixrs::BarrierAction::KnockIn
                                } else {
                                    helixrs::BarrierAction::KnockOut
                                },
                                already_touched: hit,
                            })
                            .unwrap(),
                        &m,
                    )
                };
                let ko = value(false, false);
                assert!(ko > 0. && ko < plain, "out {ko} vs {plain}");
                assert!((value(true, false) + ko - plain).abs() < 1e-6);
                assert_eq!(value(false, true), 0.);
                assert!((value(true, true) - plain).abs() < 1e-6);
            }
        }
    }
}

/// Each way an FX option's recorded exercise, barrier or smile can be wrong
/// is its own variant and its own message.
#[test]
fn each_fx_option_refusal_names_its_one_cause() {
    use helixrs::{BarrierAction, FxBarrier, FxOptionError};

    let vanilla = || option(OptionKind::Call, Strike::Absolute(1.12));
    let cash = || {
        vanilla()
            .cash_settled("EUR/USD", expiry(), usd())
            .expect("a cash-settled option")
    };
    let barrier = |lower, upper, action, already_touched| FxBarrier {
        lower,
        upper,
        action,
        already_touched,
    };
    let knock_out = |lower, upper| barrier(lower, upper, BarrierAction::KnockOut, false);
    let mut early_delivery = vanilla();
    early_delivery.delivery = expiry().yesterday().expect("a day before expiry");

    let cases = [
        (
            cash().with_exercise_decision(true).unwrap_err(),
            FxOptionError::DecisionOnCashSettlement,
        ),
        (
            option(OptionKind::Call, Strike::AtDelta(0.25))
                .with_exercise_decision(true)
                .unwrap_err(),
            FxOptionError::DecisionWithoutStrike,
        ),
        (
            cash().with_vanna_volga().unwrap_err(),
            FxOptionError::FeatureOnCashSettlement,
        ),
        (
            vanilla().american().with_vanna_volga().unwrap_err(),
            FxOptionError::FeatureNotEuropean,
        ),
        (
            early_delivery.with_vanna_volga().unwrap_err(),
            FxOptionError::DeliveryBeforeExpiry,
        ),
        (
            vanilla()
                .with_fx_barrier(knock_out(None, None))
                .unwrap_err(),
            FxOptionError::NoBarrierLevel,
        ),
        (
            vanilla()
                .with_fx_barrier(knock_out(Some(-1.0), None))
                .unwrap_err(),
            FxOptionError::BarrierLevelNotPositive,
        ),
        (
            vanilla()
                .with_fx_barrier(knock_out(Some(1.2), Some(1.0)))
                .unwrap_err(),
            FxOptionError::BarrierLevelsNotOrdered,
        ),
        (
            vanilla()
                .with_exercise_decision(true)
                .unwrap()
                .with_fx_barrier(barrier(Some(1.0), None, BarrierAction::KnockIn, false))
                .unwrap_err(),
            FxOptionError::BarrierHistory,
        ),
    ];
    let mut messages = std::collections::BTreeSet::new();
    for (error, expected) in cases {
        assert_eq!(error, expected);
        assert_eq!(error.to_string(), error.reason());
        messages.insert(error.to_string());
    }
    assert_eq!(messages.len(), 9, "one message per cause: {messages:?}");
}
