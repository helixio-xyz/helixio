//! A credit-linked swap, held to the products it generalises.
//!
//! The swap has no payoff of its own, so its value is
//! pinned by identities. A received contingent coupon leg with a recovery leg
//! of face is the structured note tagged to the same issuer; a default leg of
//! the notional over a CDS's protection dates is that CDS's protection leg,
//! up to the midpoint rule against the exact kernel; an all-independent swap
//! is its legs; a swap in two currencies is the two single-currency swaps at
//! spot; a contractual recovery equal to the market's leaves the value alone
//! and the recovery row at zero. The adjoint, the forward_values and central
//! differences agree on every market input. A made-up trade on round terms is
//! held to closed forms on the flat curves.

// Each identity is one test walking every mode and every input: the length is
// the enumeration, not the logic. The day ratios are whole days of a coupon
// period and the synthetic trade's year count, far below 2^53.
#![allow(clippy::too_many_lines, clippy::cast_precision_loss)]

use crate::common::{d, eur, usd, valuation};
use std::sync::Arc;

use helixrs::qad::{FirstOrderForward, SecondOrderForward};
use jiff::civil::Date;

use helixrs::cashflows::coupons::{AnyCoupon, Redemption};
use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};
use helixrs::market::context::PricingError;
use helixrs::market::risk::{CurveId, MarketInputId, RiskAxis};
use helixrs::marketdata::fx::{CurrencyPair, FxRates};
use helixrs::statics::templates::credit::cds_standard;
use helixrs::{
    AccrualOnDefault, AnyInstrument, Book, CollateralSpec, CreditCurveId, CreditDefaultSwap,
    CreditLinkedSwap, Currency, Curve, DayCountFraction, DefaultPaymentTime, Direction, FlatHazard,
    Leg, LegRole, MarketContext, PiecewiseDiscount, Priceable, PricingRiskFactors, RoleLeg,
    Schedule, StructuredNote, Survival, Trade,
};

const FACE: f64 = 1_000_000.0;
const IDX: &str = "USD-SOFR";
const SPOT: f64 = 1.10;

fn cash(currency: Currency) -> CollateralSpec {
    CollateralSpec::Currency(currency)
}
/// The entity's curve in `currency`: the standard tier and clause.
fn acme(currency: Currency) -> CreditCurveId {
    "ACME/SeniorUnSec/XR14/USD"
        .parse::<CreditCurveId>()
        .expect("an identity")
        .reference()
        .cloned()
        .expect("a name")
        .in_currency(currency)
}
/// Annual dates from the valuation date: the swap's and the note's schedule.
fn dates() -> Vec<Date> {
    vec![
        valuation(),
        d(2027, 1, 4),
        d(2028, 1, 3),
        d(2029, 1, 2),
        d(2030, 1, 2),
        d(2031, 1, 2),
    ]
}
fn schedule() -> Schedule {
    Schedule::from_dates(dates()).expect("a schedule")
}
fn terms(currency: Currency, direction: Direction) -> LegTerms {
    LegTerms {
        notional: FACE,
        day_count: DayCountFraction::Act360,
        currency,
        direction,
        payment: PaymentRule::none(),
    }
}
/// A flat zero curve whose nodes are the schedule's payment dates, so the
/// swap's node grid is the note's coupon grid.
fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = dates()[1..]
        .iter()
        .map(|&date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    ))
}
fn flat(hazard: f64) -> Arc<Survival> {
    Arc::new(Survival::FlatHazard(
        FlatHazard::new(valuation(), hazard, DayCountFraction::Act365Fixed).expect("a curve"),
    ))
}
fn fx() -> FxRates {
    FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), SPOT)]).expect("well formed")
}
fn market() -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(cash(usd()), curve(0.03))
        .with_discount(cash(eur()), curve(0.02))
        .with_projection(IDX, curve(0.032))
        .with_credit_curve(acme(usd()), flat(0.020), Some(0.40))
        .with_credit_curve(acme(eur()), flat(0.018), Some(0.35))
        .with_fx_rates(fx())
}
/// Dated amounts, one per date.
fn amounts(currency: Currency, pairs: &[(Date, f64)], direction: Direction) -> Leg {
    Leg::new(
        pairs
            .iter()
            .map(|&(date, amount)| {
                AnyCoupon::Redemption(Redemption {
                    payment_date: date,
                    payment_ordinal: helixrs::dates::ordinal(date),
                    amount,
                    currency,
                })
            })
            .collect(),
        direction,
    )
}
fn face_on(currency: Currency, dates: &[Date], direction: Direction) -> Leg {
    let pairs: Vec<(Date, f64)> = dates.iter().map(|&d| (d, FACE)).collect();
    amounts(currency, &pairs, direction)
}
fn role(leg: Leg, role: LegRole) -> RoleLeg {
    let currency = leg.currency().expect("a currency");
    RoleLeg::new(leg, role, cash(currency))
}
fn swap(
    currency: Currency,
    legs: Vec<RoleLeg>,
    accrual: AccrualOnDefault,
    fixed_recovery: Option<f64>,
    timing: DefaultPaymentTime,
) -> CreditLinkedSwap {
    CreditLinkedSwap::new(
        acme(currency),
        currency,
        cash(currency),
        legs,
        accrual,
        fixed_recovery,
        timing,
    )
    .expect("well formed")
}
fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    m.priced(&product.risk_factors().expect("declares"), |v| {
        product.npv(v)
    })
    .expect("a value")
}
fn diagnostics(
    s: &CreditLinkedSwap,
    m: &MarketContext,
) -> helixrs::instruments::credit_linked::CreditLinkedSwapDiagnostics {
    m.priced(&s.risk_factors().expect("declares"), |v| s.diagnostics(v))
        .expect("a value")
}
fn booked(product: AnyInstrument) -> Book {
    Book::new().with(Trade::new("CLS", product, 1.0))
}
fn cls(s: &CreditLinkedSwap) -> AnyInstrument {
    AnyInstrument::CreditLinkedSwap(Box::new(s.clone()))
}
/// The book's adjoint rows on `axis`.
fn rows(m: &MarketContext, product: AnyInstrument, axis: RiskAxis) -> Vec<(MarketInputId, f64)> {
    let (_, risk) = booked(product).risk_on(m).expect("values and risks");
    risk.on_axis(axis)
        .into_iter()
        .map(|e| (e.id.clone(), e.value))
        .collect()
}
fn recovery_row(rows: &[(MarketInputId, f64)], credit: &CreditCurveId) -> Option<f64> {
    rows.iter()
        .find(|(id, _)| matches!(id, MarketInputId::Recovery { credit: c } if c == credit))
        .map(|(_, v)| *v)
}
fn ids(m: &MarketContext) -> Vec<MarketInputId> {
    let lifted = m.lift::<f64>();
    m.view(&lifted).expect("layout").input_ids()
}
fn value_bumped(m: &MarketContext, product: &AnyInstrument, index: usize, bump: f64) -> f64 {
    let mut lifted = m.lift::<f64>();
    lifted.parameters_mut()[index] += bump;
    m.view(&lifted)
        .expect("layout")
        .npv(product)
        .expect("prices")
}
fn first_order_forward_along(
    m: &MarketContext,
    product: &AnyInstrument,
    index: usize,
) -> FirstOrderForward<f64> {
    let lifted = m
        .lift_seeded::<FirstOrderForward<f64>>(index)
        .expect("an input");
    m.view(&lifted)
        .expect("layout")
        .npv(product)
        .expect("prices")
}
/// Today's EUR/USD rate along input `index`: the quote carried from its
/// settlement through each currency's own curve, in the mode, so the
/// settlement factors' derivatives come with it.
fn today_along(m: &MarketContext, index: usize) -> FirstOrderForward<f64> {
    let lifted = m
        .lift_seeded::<FirstOrderForward<f64>>(index)
        .expect("an input");
    let view = m.view(&lifted).expect("layout");
    view.fx_view()
        .expect("fx")
        .today_rate(CurrencyPair::new(eur(), usd()), |c, date| {
            Ok::<FirstOrderForward<f64>, PricingError>(helixrs::YieldCurve::discount(
                &view.curve(&CurveId::Discount(helixrs::CollateralSpec::Currency(c)))?,
                date,
            )?)
        })
        .expect("a dated quote")
}
fn second_order_forward_along(
    m: &MarketContext,
    product: &AnyInstrument,
    index: usize,
) -> SecondOrderForward<f64> {
    let lifted = m
        .lift_seeded::<SecondOrderForward<f64>>(index)
        .expect("an input");
    m.view(&lifted)
        .expect("layout")
        .npv(product)
        .expect("prices")
}
fn close(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * a.abs().max(b.abs()).max(1e-9)
}

// --- identity 1: the structured note ---------------------------------------------

/// A received contingent leg carrying the note's coupons and its redemption,
/// with a recovery leg of face on the coupon dates, at default: the note
/// tagged to the same issuer, in every mode.
#[test]
fn a_funded_shape_is_the_structured_note() {
    let m = market();
    let coupons = fixed_rate_leg(&schedule(), &terms(usd(), Direction::Receive), 0.05);
    let note = StructuredNote::new(&coupons, FACE, cash(usd()))
        .expect("a note")
        .issued_by(acme(usd()));
    let s = swap(
        usd(),
        vec![
            role(note.coupons.clone(), LegRole::Contingent),
            role(
                face_on(usd(), &dates()[1..], Direction::Receive),
                LegRole::Recovery,
            ),
        ],
        AccrualOnDefault::None,
        None,
        DefaultPaymentTime::AtDefault,
    );
    let (a, b) = (npv(&note, &m), npv(&s, &m));
    assert!(close(a, b, 1e-13), "note {a} against swap {b}");
    let d = diagnostics(&s, &m);
    assert_eq!(d.independent, 0.0);
    assert_eq!(d.contingent_accrual, 0.0);
    assert_eq!(d.default_payments, 0.0);
    assert!(d.contingent > 0.0 && d.recovery_payments > 0.0);

    // The adjoint: row for row.
    let note_product = AnyInstrument::StructuredNote(Box::new(note.clone()));
    let (va, ra) = booked(note_product.clone()).risk_on(&m).expect("risks");
    let (vb, rb) = booked(cls(&s)).risk_on(&m).expect("risks");
    assert!(close(va, vb, 1e-13));
    assert!(!ra.entries().is_empty());
    for e in ra.entries() {
        let other = rb.get(&e.id).unwrap_or(0.0);
        assert!(
            close(e.value, other, 1e-9),
            "{}: note {} against swap {other}",
            e.id,
            e.value
        );
    }
    // The forward_values, along every input.
    let swap_product = cls(&s);
    for index in 0..m.parameter_count() {
        let (j1n, j1s) = (
            first_order_forward_along(&m, &note_product, index),
            first_order_forward_along(&m, &swap_product, index),
        );
        assert!(close(j1n.value(), j1s.value(), 1e-13));
        assert!(
            close(j1n.first_derivative(), j1s.first_derivative(), 1e-9),
            "input {index}"
        );
        let (j2n, j2s) = (
            second_order_forward_along(&m, &note_product, index),
            second_order_forward_along(&m, &swap_product, index),
        );
        assert!(close(j2n.first_derivative(), j2s.first_derivative(), 1e-9));
        assert!(
            close(j2n.second_derivative(), j2s.second_derivative(), 1e-8),
            "input {index}"
        );
    }
}

// --- identities 2 and 3: the CDS protection leg; plain legs ---------------------

/// A default leg paying the notional on a CDS's protection dates is the
/// CDS's protection leg on the same grid, up to the midpoint rule the swap
/// uses against the CDS's exact
/// flat-hazard kernel: a few parts in ten thousand on annual intervals.
#[test]
fn a_default_leg_is_the_cds_protection_leg() {
    let m = market();
    let cds = CreditDefaultSwap::standard(&cds_standard(), valuation(), "ACME", usd(), 5, FACE)
        .with_coupon(0.01)
        .build()
        .expect("a standard contract")
        .with_fixed_recovery(0.40);
    assert_eq!(cds.credit, acme(usd()));
    let protection = m
        .priced(&cds.risk_factors().expect("declares"), |v| {
            cds.diagnostics(v)
        })
        .expect("prices")
        .protection;
    let after: Vec<Date> = cds
        .protection_grid
        .iter()
        .copied()
        .filter(|d| *d > valuation())
        .collect();
    let s = swap(
        usd(),
        vec![role(
            face_on(usd(), &after, Direction::Receive),
            LegRole::Default,
        )],
        AccrualOnDefault::None,
        Some(0.40),
        DefaultPaymentTime::AtDefault,
    );
    let d = diagnostics(&s, &m);
    let rel = (d.default_payments - protection).abs() / protection.abs();
    assert!(
        rel < 1e-3,
        "default leg {} against protection {protection}: {rel:e}",
        d.default_payments
    );
    assert!(
        rel > 0.0,
        "the midpoint rule and the kernel differ, by design"
    );
}

/// Independent legs are the legs: bit for bit.
#[test]
fn an_all_independent_swap_is_its_legs() {
    let m = market();
    let fixed = fixed_rate_leg(&schedule(), &terms(usd(), Direction::Receive), 0.03);
    let floating = ibor_leg(&schedule(), &terms(usd(), Direction::Pay), IDX, 1.0, 0.0);
    let s = swap(
        usd(),
        vec![
            role(fixed.clone(), LegRole::Independent),
            role(floating.clone(), LegRole::Independent),
        ],
        AccrualOnDefault::Halfway,
        None,
        DefaultPaymentTime::AtDefault,
    );
    let plain = m
        .priced(&s.risk_factors().expect("declares"), |v| {
            let a = fixed
                .npv(&v.disc, v, &v.fixings)
                .map_err(PricingError::from)?;
            let b = floating
                .npv(&v.disc, v, &v.fixings)
                .map_err(PricingError::from)?;
            Ok(a + b)
        })
        .expect("prices");
    assert_eq!(npv(&s, &m), plain);
    let d = diagnostics(&s, &m);
    assert_eq!(d.independent, plain);
    assert_eq!(
        d.contingent + d.contingent_accrual + d.default_payments + d.recovery_payments,
        0.0
    );
}

// --- identity 4: two currencies -------------------------------------------------------

fn usd_legs() -> Vec<RoleLeg> {
    vec![role(
        fixed_rate_leg(&schedule(), &terms(usd(), Direction::Receive), 0.05),
        LegRole::Contingent,
    )]
}
fn eur_legs() -> Vec<RoleLeg> {
    vec![
        role(
            face_on(eur(), &dates()[1..], Direction::Pay),
            LegRole::Default,
        ),
        role(
            fixed_rate_leg(&schedule(), &terms(eur(), Direction::Receive), 0.02),
            LegRole::Independent,
        ),
    ]
}

/// A swap with legs in two currencies is the single-currency swap on each
/// currency's legs, converted at today's rate and summed — in value and along
/// every input but the spot itself, whose row is the converted EUR value.
#[test]
fn two_currencies_are_two_swaps_at_spot() {
    let m = market();
    let both = swap(
        usd(),
        usd_legs().into_iter().chain(eur_legs()).collect(),
        AccrualOnDefault::Halfway,
        Some(0.40),
        DefaultPaymentTime::AtDefault,
    );
    let a = swap(
        usd(),
        usd_legs(),
        AccrualOnDefault::Halfway,
        Some(0.40),
        DefaultPaymentTime::AtDefault,
    );
    let b = swap(
        eur(),
        eur_legs(),
        AccrualOnDefault::Halfway,
        Some(0.40),
        DefaultPaymentTime::AtDefault,
    );
    assert_eq!(both.foreign_credits(), &[acme(eur())]);
    assert_eq!(both.foreign_collaterals(), &[cash(eur())]);
    let (v_both, v_a, v_b) = (npv(&both, &m), npv(&a, &m), npv(&b, &m));
    // The quote settles at spot: the euro value converts at today's rate,
    // each currency on its own cash collateral.
    let today = m
        .fx_rate_today(helixrs::CurrencyPair::new(eur(), usd()), eur(), usd())
        .expect("a dated quote over held curves");
    assert!(
        close(v_both, v_a + v_b * today, 1e-12),
        "{v_both} against {v_a} + {v_b} × {today}"
    );
    let d = diagnostics(&both, &m);
    let (da, db) = (diagnostics(&a, &m), diagnostics(&b, &m));
    assert!(close(d.contingent, da.contingent, 1e-12));
    assert!(close(
        d.default_payments,
        db.default_payments * today,
        1e-12
    ));
    assert!(close(d.independent, db.independent * today, 1e-12));
    let (p_both, p_a, p_b) = (cls(&both), cls(&a), cls(&b));
    for (index, id) in ids(&m).iter().enumerate() {
        let j = first_order_forward_along(&m, &p_both, index);
        // The quote's row is the EUR value at the carry; a curve's row adds
        // what the carry itself does through that curve's settlement factor.
        let expected = match id {
            MarketInputId::FxSpot { .. } => v_b * today / SPOT,
            _ => {
                first_order_forward_along(&m, &p_a, index).first_derivative()
                    + first_order_forward_along(&m, &p_b, index).first_derivative() * today
                    + v_b * today_along(&m, index).first_derivative()
            }
        };
        assert!(
            close(j.first_derivative(), expected, 1e-9),
            "{id}: {} against {expected}",
            j.first_derivative()
        );
    }
}

/// The entity's curve in a leg's currency must be in the market: no other
/// currency's curve stands in. A spot pair the market lacks is refused by
/// name when the leg's value converts.
#[test]
fn a_missing_curve_or_spot_is_refused_by_name() {
    let both = swap(
        usd(),
        usd_legs().into_iter().chain(eur_legs()).collect(),
        AccrualOnDefault::Halfway,
        None,
        DefaultPaymentTime::AtDefault,
    );
    let factors = both.risk_factors().expect("declares");
    let without_eur_credit = MarketContext::new(valuation())
        .with_discount(cash(usd()), curve(0.03))
        .with_discount(cash(eur()), curve(0.02))
        .with_credit_curve(acme(usd()), flat(0.020), Some(0.40))
        .with_fx_rates(fx());
    let err = without_eur_credit
        .priced(&factors, |v| both.npv(v))
        .expect_err("no EUR curve");
    match &err {
        PricingError::MissingCurve { key, .. } => {
            assert!(key.contains("ACME") && key.contains("EUR"), "{key}");
        }
        other => panic!("not a missing curve: {other}"),
    }
    let without_spot = MarketContext::new(valuation())
        .with_discount(cash(usd()), curve(0.03))
        .with_discount(cash(eur()), curve(0.02))
        .with_credit_curve(acme(usd()), flat(0.020), Some(0.40))
        .with_credit_curve(acme(eur()), flat(0.018), Some(0.35));
    let err = without_spot
        .priced(&factors, |v| both.npv(v))
        .expect_err("no spot");
    let text = err.to_string();
    assert!(text.contains("EUR") && text.contains("USD"), "{text}");
}

// --- identity 5: recovery ---------------------------------------------------------------

/// A contractual recovery equal to the market's gives the same value and
/// leaves the recovery row at zero; the market's moves it. A leg in another
/// currency reads the primary curve's recovery, not its own curve's.
#[test]
fn recovery_is_the_primary_curves_unless_fixed() {
    let m = market();
    let legs = || {
        vec![role(
            face_on(usd(), &dates()[1..], Direction::Receive),
            LegRole::Default,
        )]
    };
    let on_market = swap(
        usd(),
        legs(),
        AccrualOnDefault::None,
        None,
        DefaultPaymentTime::AtDefault,
    );
    let fixed = swap(
        usd(),
        legs(),
        AccrualOnDefault::None,
        Some(0.40),
        DefaultPaymentTime::AtDefault,
    );
    assert_eq!(npv(&on_market, &m), npv(&fixed, &m));
    assert!(
        on_market
            .risk_factors()
            .expect("declares")
            .needs_market_recovery
    );
    assert!(
        !fixed
            .risk_factors()
            .expect("declares")
            .needs_market_recovery
    );
    let live = rows(&m, cls(&on_market), RiskAxis::Recovery);
    let row = recovery_row(&live, &acme(usd())).expect("a row for the entity");
    assert!(
        row < 0.0,
        "a received default leg loses value as recovery rises: {row}"
    );
    let held = rows(&m, cls(&fixed), RiskAxis::Recovery);
    assert_eq!(recovery_row(&held, &acme(usd())).unwrap_or(0.0), 0.0);

    // A EUR default leg on a USD-currency swap: the USD curve's 0.40, not the
    // EUR curve's 0.35.
    let eur_leg = || {
        vec![role(
            face_on(eur(), &dates()[1..], Direction::Receive),
            LegRole::Default,
        )]
    };
    let foreign = swap(
        usd(),
        eur_leg(),
        AccrualOnDefault::None,
        None,
        DefaultPaymentTime::AtDefault,
    );
    let at_40 = swap(
        usd(),
        eur_leg(),
        AccrualOnDefault::None,
        Some(0.40),
        DefaultPaymentTime::AtDefault,
    );
    let at_35 = swap(
        usd(),
        eur_leg(),
        AccrualOnDefault::None,
        Some(0.35),
        DefaultPaymentTime::AtDefault,
    );
    assert_eq!(npv(&foreign, &m), npv(&at_40, &m));
    assert_ne!(npv(&foreign, &m), npv(&at_35, &m));
    let live = rows(&m, cls(&foreign), RiskAxis::Recovery);
    assert!(recovery_row(&live, &acme(usd())).expect("the primary row") != 0.0);
    assert_eq!(recovery_row(&live, &acme(eur())).unwrap_or(0.0), 0.0);
}

// --- timing and accrual ------------------------------------------------------------------

/// Paying later discounts more: at default, then at the period's end, then
/// at maturity, on a positively sloped curve.
#[test]
fn later_payment_timing_is_worth_less() {
    let m = market();
    let value = |timing| {
        npv(
            &swap(
                usd(),
                vec![role(
                    face_on(usd(), &dates()[1..], Direction::Receive),
                    LegRole::Default,
                )],
                AccrualOnDefault::None,
                None,
                timing,
            ),
            &m,
        )
    };
    let (at_default, at_end, at_maturity) = (
        value(DefaultPaymentTime::AtDefault),
        value(DefaultPaymentTime::AtPeriodEnd),
        value(DefaultPaymentTime::AtMaturity),
    );
    assert!(at_default > at_end, "{at_default} > {at_end}");
    assert!(at_end > at_maturity, "{at_end} > {at_maturity}");
    // Every rule's vocabulary spelling parses back.
    for (timing, code) in [
        (DefaultPaymentTime::AtDefault, "at_default"),
        (DefaultPaymentTime::AtPeriodEnd, "at_period_end"),
        (DefaultPaymentTime::AtMaturity, "at_maturity"),
    ] {
        assert_eq!(timing.code(), code);
        assert_eq!(code.parse::<DefaultPaymentTime>().expect("parses"), timing);
    }
}

/// The halfway rule settles each coupon's
/// accrual to the midpoint of what remains of its period with the period's
/// default probability, discounted from the midpoint — the arithmetic
/// repeated by hand; `None` settles nothing; the proportional rule is the
/// exact integral, close to the halfway one.
#[test]
fn accrual_on_default_follows_the_swaps_rule() {
    let m = market();
    let coupons = fixed_rate_leg(&schedule(), &terms(usd(), Direction::Receive), 0.05);
    let build = |accrual| {
        swap(
            usd(),
            vec![role(coupons.clone(), LegRole::Contingent)],
            accrual,
            None,
            DefaultPaymentTime::AtDefault,
        )
    };
    let none = diagnostics(&build(AccrualOnDefault::None), &m);
    assert_eq!(none.contingent_accrual, 0.0);
    let halfway = build(AccrualOnDefault::Halfway);
    let d = diagnostics(&halfway, &m);
    assert!(d.contingent_accrual > 0.0);
    assert_eq!(d.contingent, none.contingent);
    let by_hand = m
        .priced(&halfway.risk_factors().expect("declares"), |v| {
            use helixrs::curves::discount::YieldCurve;
            use helixrs::curves::survival::SurvivalProbability;
            let credit = v.credit.as_ref().expect("resolved");
            let mut total = 0.0;
            for c in coupons.coupons() {
                let (start0, end) = (c.accrual_start().unwrap(), c.accrual_end().unwrap());
                let start = start0.max(v.as_of);
                let mid = start + jiff::Span::new().days((end - start).get_days() / 2);
                let fraction =
                    f64::from((mid - start0).get_days()) / f64::from((end - start0).get_days());
                let amount = c.notional() * c.year_fraction() * c.contract_rate().unwrap();
                total += amount
                    * fraction
                    * (credit.survival_probability(start)? - credit.survival_probability(end)?)
                    * v.disc.discount(mid)?;
            }
            Ok(total)
        })
        .expect("prices");
    assert!(
        close(d.contingent_accrual, by_hand, 1e-12),
        "{} against {by_hand}",
        d.contingent_accrual
    );
    let p = diagnostics(&build(AccrualOnDefault::Proportional), &m);
    assert!(p.contingent_accrual > 0.0);
    assert!(
        close(p.contingent_accrual, d.contingent_accrual, 0.05),
        "proportional {} against halfway {}",
        p.contingent_accrual,
        d.contingent_accrual
    );
}

/// The five components sum to the value within rounding, in both currencies.
#[test]
fn the_components_sum_to_the_value() {
    let m = market();
    let s = swap(
        usd(),
        vec![
            role(
                fixed_rate_leg(&schedule(), &terms(usd(), Direction::Receive), 0.05),
                LegRole::Contingent,
            ),
            role(
                face_on(usd(), &dates()[1..], Direction::Receive),
                LegRole::Recovery,
            ),
            role(
                face_on(eur(), &dates()[1..], Direction::Pay),
                LegRole::Default,
            ),
            role(
                ibor_leg(&schedule(), &terms(usd(), Direction::Pay), IDX, 1.0, 0.0),
                LegRole::Independent,
            ),
        ],
        AccrualOnDefault::Halfway,
        None,
        DefaultPaymentTime::AtPeriodEnd,
    );
    let d = diagnostics(&s, &m);
    let sum = d.independent
        + d.contingent
        + d.contingent_accrual
        + d.default_payments
        + d.recovery_payments;
    assert!(
        (sum - d.npv).abs() <= d.npv.abs() * f64::EPSILON,
        "{sum} against {}",
        d.npv
    );
    assert_eq!(d.npv, npv(&s, &m));
    for part in [
        d.independent,
        d.contingent,
        d.contingent_accrual,
        d.default_payments,
        d.recovery_payments,
    ] {
        assert!(part != 0.0 && part.is_finite());
    }
}

// --- the declaration and the ladder -----------------------------------------------------------

/// A two-currency swap with an IBOR contingent leg and a fixed default leg
/// declares both discount curves, the projection, both credit curves and
/// the market recovery, and its ladder carries a row on each: Rate for the
/// three curves, Credit for both entities, Recovery for the primary curve,
/// Fx for the spot.
#[test]
fn the_declaration_and_the_ladder_name_every_curve() {
    let m = market();
    let s = swap(
        usd(),
        vec![
            role(
                ibor_leg(
                    &schedule(),
                    &terms(usd(), Direction::Receive),
                    IDX,
                    1.0,
                    0.0,
                ),
                LegRole::Contingent,
            ),
            role(
                fixed_rate_leg(&schedule(), &terms(eur(), Direction::Pay), 1.0),
                LegRole::Default,
            ),
        ],
        AccrualOnDefault::Halfway,
        None,
        DefaultPaymentTime::AtDefault,
    );
    let f = s.risk_factors().expect("declares");
    assert_eq!(f.discount, &cash(usd()));
    assert_eq!(f.foreign_discount, None);
    assert_eq!(
        f.foreign_discounts().collect::<Vec<_>>(),
        vec![&cash(eur())]
    );
    assert_eq!(f.credit_entity, Some(&acme(usd())));
    assert_eq!(f.credit_basket, Some(&[acme(eur())][..]));
    assert!(f.needs_market_recovery);
    assert_eq!(f.projection, Some(IDX));
    for axis in [
        RiskAxis::Rate,
        RiskAxis::Credit,
        RiskAxis::Recovery,
        RiskAxis::Fx,
    ] {
        assert!(f.axes().contains(axis), "{axis:?}");
    }
    assert!(!f.axes().contains(RiskAxis::RateVol));
    let needs = f.needs();
    assert!(
        needs.contains(&("foreign_discount_basket".to_owned(), "EUR".to_owned())),
        "{needs:?}"
    );

    let product = cls(&s);
    let curves_on = |axis| -> Vec<CurveId> {
        rows(&m, product.clone(), axis)
            .into_iter()
            .filter(|(_, v)| *v != 0.0)
            .filter_map(|(id, _)| id.curve().cloned())
            .collect()
    };
    let rate = curves_on(RiskAxis::Rate);
    for curve in [
        CurveId::Discount(cash(usd())),
        CurveId::Discount(cash(eur())),
        CurveId::Projection(IDX.to_owned()),
    ] {
        assert!(
            rate.contains(&curve),
            "{curve} has no live Rate row in {rate:?}"
        );
    }
    let credit = curves_on(RiskAxis::Credit);
    for curve in [CurveId::Credit(acme(usd())), CurveId::Credit(acme(eur()))] {
        assert!(
            credit.contains(&curve),
            "{curve} has no live Credit row in {credit:?}"
        );
    }
    let recovery = rows(&m, product.clone(), RiskAxis::Recovery);
    assert!(recovery_row(&recovery, &acme(usd())).expect("the primary row") != 0.0);
    let spot = rows(&m, product, RiskAxis::Fx);
    let pair = CurrencyPair::new(eur(), usd());
    let fx_row = spot
        .iter()
        .find(|(id, _)| matches!(id, MarketInputId::FxSpot { pair: p } if *p == pair))
        .map(|(_, v)| *v)
        .expect("a spot row");
    assert!(fx_row != 0.0);

    // Three collateral keys: every one beyond the trade's is listed.
    let three = swap(
        usd(),
        vec![
            role(
                fixed_rate_leg(&schedule(), &terms(usd(), Direction::Receive), 0.05),
                LegRole::Contingent,
            ),
            role(
                face_on(eur(), &dates()[1..], Direction::Pay),
                LegRole::Default,
            ),
            RoleLeg::new(
                face_on(eur(), &dates()[1..], Direction::Receive),
                LegRole::Recovery,
                CollateralSpec::under_csa(eur(), usd()),
            ),
        ],
        AccrualOnDefault::Halfway,
        None,
        DefaultPaymentTime::AtDefault,
    );
    let f = three.risk_factors().expect("declares");
    assert_eq!(
        f.foreign_discounts().collect::<Vec<_>>(),
        vec![&cash(eur()), &CollateralSpec::under_csa(eur(), usd())]
    );
}

/// The adjoint rows, the first-order forward_value and a central difference agree on
/// every market input, and the second-order forward_value's value and first derivative
/// are the first-order forward_value's.
#[test]
fn the_adjoint_matches_bumping_and_the_forward_values() {
    const H: f64 = 1e-6;
    let m = market();
    let s = swap(
        usd(),
        vec![
            role(
                ibor_leg(
                    &schedule(),
                    &terms(usd(), Direction::Receive),
                    IDX,
                    1.0,
                    0.0,
                ),
                LegRole::Contingent,
            ),
            role(
                face_on(usd(), &dates()[1..], Direction::Receive),
                LegRole::Recovery,
            ),
            role(
                face_on(eur(), &dates()[1..], Direction::Pay),
                LegRole::Default,
            ),
            role(
                fixed_rate_leg(&schedule(), &terms(eur(), Direction::Pay), 0.02),
                LegRole::Independent,
            ),
        ],
        AccrualOnDefault::Proportional,
        None,
        DefaultPaymentTime::AtPeriodEnd,
    );
    let product = cls(&s);
    let (value, risk) = booked(product.clone()).risk_on(&m).expect("risks");
    assert_eq!(value, npv(&s, &m));
    let mut moved = 0;
    for (index, id) in ids(&m).iter().enumerate() {
        let adjoint = risk.get(id).unwrap_or(0.0);
        let fd = (value_bumped(&m, &product, index, H) - value_bumped(&m, &product, index, -H))
            / (2.0 * H);
        assert!(
            (adjoint - fd).abs() / fd.abs().max(1.0) < 1e-5,
            "{id}: adjoint {adjoint:e} against a central difference of {fd:e}"
        );
        let j1 = first_order_forward_along(&m, &product, index);
        assert_eq!(j1.value(), value);
        assert!(
            close(j1.first_derivative(), adjoint, 1e-9),
            "{id}: forward_value {} against {adjoint}",
            j1.first_derivative()
        );
        let j2 = second_order_forward_along(&m, &product, index);
        assert_eq!(j2.value(), value);
        assert!(close(j2.first_derivative(), j1.first_derivative(), 1e-12));
        if adjoint != 0.0 {
            moved += 1;
        }
    }
    assert!(moved >= 8, "{moved} inputs move the swap");
}

// --- a synthetic trade against closed forms ----------------------------------------------------

/// A made-up trade on round terms, held to closed forms worked out here
/// rather than to a stored figure. On the flat 3% zero curve and the flat 2%
/// hazard of [`market`], with `t` in ACT/365F years from the valuation date:
///
/// - an independent 1,000 dated before the valuation date is worth nothing;
/// - a received contingent 5% ACT/360 annual coupon on 100m, and a received
///   contingent 10m at maturity, are each the amount times `exp(-(r + h) t)`;
/// - a paid recovery leg of 1m, 2m, ... 5m on the annual dates pays, for a
///   default in year `i`, the recovery of that year's amount at default, by
///   the swap's midpoint rule: `R A_i exp(-r t_mid) (exp(-h t_{i-1}) -
///   exp(-h t_i))`, the midpoint in whole days, rounded down.
///
/// No accrual settles on default, and the recovery is the market's 40%.
#[test]
fn a_synthetic_trade_matches_its_closed_forms() {
    const NOTIONAL: f64 = 100_000_000.0;
    const COUPON: f64 = 0.05;
    const FINAL_AMOUNT: f64 = 10_000_000.0;
    const STEP: f64 = 1_000_000.0;
    let (r, h, recovery_rate) = (0.03, 0.020, 0.40);
    let m = market();
    let fixed = fixed_rate_leg(
        &schedule(),
        &LegTerms {
            notional: NOTIONAL,
            ..terms(usd(), Direction::Receive)
        },
        COUPON,
    );
    let maturity = d(2031, 1, 2);
    let steps: Vec<(Date, f64)> = dates()[1..]
        .iter()
        .enumerate()
        .map(|(i, &date)| (date, STEP * (i + 1) as f64))
        .collect();
    let s = swap(
        usd(),
        vec![
            role(
                amounts(usd(), &[(d(2025, 1, 2), 1_000.0)], Direction::Receive),
                LegRole::Independent,
            ),
            role(fixed, LegRole::Contingent),
            role(
                amounts(usd(), &[(maturity, FINAL_AMOUNT)], Direction::Receive),
                LegRole::Contingent,
            ),
            role(amounts(usd(), &steps, Direction::Pay), LegRole::Recovery),
        ],
        AccrualOnDefault::None,
        None,
        DefaultPaymentTime::AtDefault,
    );
    assert_eq!(s.maturity(), maturity);

    // The closed forms.
    let t = |date: Date| DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
    let discount = |date: Date| (-r * t(date)).exp();
    let survival = |date: Date| (-h * t(date)).exp();
    let risky = |date: Date| discount(date) * survival(date);
    let grid = dates();
    let mut contingent = FINAL_AMOUNT * risky(maturity);
    let mut recovery_payments = 0.0;
    for (i, pair) in grid.windows(2).enumerate() {
        let (start, end) = (pair[0], pair[1]);
        let accrual = DayCountFraction::Act360.year_fraction(start, end);
        contingent += NOTIONAL * COUPON * accrual * risky(end);
        let mid = start + jiff::Span::new().days((end - start).get_days() / 2);
        recovery_payments -= recovery_rate
            * STEP
            * (i + 1) as f64
            * discount(mid)
            * (survival(start) - survival(end));
    }

    let dg = diagnostics(&s, &m);
    assert_eq!(dg.independent, 0.0, "the independent amount is in the past");
    assert_eq!(dg.contingent_accrual, 0.0, "no accrual settles on default");
    assert_eq!(dg.default_payments, 0.0, "no default payments");
    assert!(
        close(dg.contingent, contingent, 1e-12),
        "contingent {} against {contingent}",
        dg.contingent
    );
    assert!(
        close(dg.recovery_payments, recovery_payments, 1e-12),
        "recovery {} against {recovery_payments}",
        dg.recovery_payments
    );
    assert!(close(dg.npv, contingent + recovery_payments, 1e-12));
    assert_eq!(npv(&s, &m), dg.npv);
}
