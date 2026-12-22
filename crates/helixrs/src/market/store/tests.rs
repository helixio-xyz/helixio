use super::identifiers::{InputId, SourceRef, Span};
use super::state::Term;
use super::{LiftedMarket, MarketContext, PinnedCurve, npv, risk_with};
use crate::calibration::{CurveProvenance, ProvenanceEntry};
use crate::cashflows::coupons::Direction;
use crate::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg, ibor_leg};
use crate::curves::discount::PiecewiseDiscount;
use crate::curves::family::Curve;
use crate::curves::inflation::{Inflation, LevelInterpolation, PiecewiseInflation};
use crate::curves::interp::Interpolation;
use crate::curves::survival::{IsdaSurvival, Survival};
use crate::instruments::AnyInstrument;
use crate::instruments::credit::CreditDefaultSwap;
use crate::instruments::rates::VanillaSwap;
use crate::market::context::CollateralSpec;
use crate::market::context::PricingError;
use crate::market::context::RiskFactors;
use crate::market::risk::{CurveId, MarketInputId, RiskAxis, RiskError, RiskVector, VolSurfaceId};
use crate::marketdata::fixings::FixingStore;
use crate::marketdata::fx::{CurrencyPair, FxRates};
use crate::marketdata::fx_vol::{DeltaConvention, FxVolSmile, FxVolSurface};
use crate::qad::{Adjoint, Tape};
use crate::statics::calendars::center;
use crate::statics::daycounts::DayCountFraction;
use crate::statics::money::Currency;
use crate::statics::recipes::{CurveRecipe, CurveRecipes};
use crate::statics::schedules::Schedule;
use crate::statics::time::period::{Period, PeriodUnit};
use jiff::civil::Date;
use std::sync::Arc;

const IDX: &str = "USD-SOFR";
const NOTIONAL: f64 = 10_000_000.0;

fn d(y: i32, m: u32, day: u32) -> Date {
    crate::dates::from_ymd(y, m, day).expect("valid date")
}
fn r() -> Date {
    d(2026, 1, 1)
}
fn usd() -> Currency {
    "USD".parse().expect("a currency")
}
fn eur() -> Currency {
    "EUR".parse().expect("a currency")
}

fn discount_curve() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            r(),
            &[
                (d(2027, 1, 1), 0.9700),
                (d(2029, 1, 1), 0.9000),
                (d(2031, 1, 1), 0.8400),
                (d(2036, 1, 1), 0.7000),
            ],
        )
        .expect("well formed"),
    )
}
fn projection_curve() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            r(),
            &[
                (d(2027, 1, 1), 0.9690),
                (d(2029, 1, 1), 0.8980),
                (d(2031, 1, 1), 0.8380),
                (d(2036, 1, 1), 0.6980),
            ],
        )
        .expect("well formed"),
    )
}
/// A parallel rates scenario moves every rate curve's **zero rate**
/// and nothing else, and moves no lifted parameter at all: the shock is a
/// curve composed onto the base, which owns no free parameters, so the
/// shocked market lifts to the base's vector bit for bit.
///
/// Adding the shift to discount-curve log discount factors instead would
/// leave projection curves — where a swap book's rate delta lives — alone,
/// and would move no forward at all, because a constant shift preserves
/// every discount-factor ratio.
#[test]
fn a_parallel_scenario_moves_every_rate_curve_and_no_parameter() {
    use crate::curves::discount::YieldCurve;
    use crate::market::context::CollateralSpec;
    use crate::marketdata::fixings::FixingStore;
    use crate::trading::Scenario;

    let survival = Arc::new(Survival::Isda(
        IsdaSurvival::new(
            r(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    let fixings =
        FixingStore::from_observations(&[(IDX, d(2025, 12, 31), 0.0430)]).expect("well formed");
    let fx = FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.08)]).expect("well formed");
    let market = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount_curve()))
        .with_projection(IDX, Arc::new(projection_curve()))
        .with_repo_curve("ACME-REPO", Arc::new(repo_curve()))
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            survival,
            Some(0.40),
        )
        .with_fixings(fixings)
        .with_fx_rates(fx)
        .with_pinned_input("BETA", 0.85);

    let shift = 0.001;
    let shocked = market
        .under(&Scenario::parallel("PARALLEL_10BP", shift))
        .expect("a rates scenario");

    // The layout is the base's, parameter for parameter and id for id:
    // the shock is passive data, like a trade term.
    let (before, after) = (market.lift::<f64>(), shocked.lift::<f64>());
    assert_eq!(before.parameters(), after.parameters());
    let base_view = market.view(&before).expect("layout");
    let shocked_view = shocked.view(&after).expect("layout");
    assert_eq!(base_view.input_ids(), shocked_view.input_ids());

    // Every rate curve's zero rate moved by the shift — the projection
    // curve as much as the discount one.
    let at = d(2031, 1, 1);
    let tau = DayCountFraction::Act365Fixed.year_fraction(r(), at);
    for id in [
        CurveId::Discount(CollateralSpec::Currency(usd())),
        CurveId::Projection(IDX.to_owned()),
    ] {
        let zero = |view: &super::MarketView<'_, f64>| -> f64 {
            let df: f64 = view
                .curve(&id)
                .expect("pinned")
                .discount(at)
                .expect("in range");
            -df.ln() / tau
        };
        let moved = zero(&shocked_view) - zero(&base_view);
        assert!(
            (moved - shift).abs() < 1e-12,
            "{id}: zero rate moved {moved}, not {shift}"
        );
    }

    // Nothing off the rate axis moved: the repo curve, the hazard curve,
    // the fixings, the spot and the exogenous scalar all value the same.
    let repo = CurveId::Repo("ACME-REPO".to_owned());
    assert_eq!(
        base_view
            .curve(&repo)
            .expect("pinned")
            .discount(at)
            .expect("in range"),
        shocked_view
            .curve(&repo)
            .expect("pinned")
            .discount(at)
            .expect("in range")
    );
    let survival = |view: &super::MarketView<'_, f64>| -> f64 {
        use crate::curves::survival::SurvivalProbability;
        view.credit(&"ACME/SeniorUnSec/XR14/USD".parse().unwrap())
            .expect("pinned")
            .survival_probability(at)
            .expect("in range")
    };
    assert_eq!(survival(&base_view), survival(&shocked_view));
    assert_eq!(market.fx(), shocked.fx());
    assert_eq!(market.fixings(), shocked.fixings());
    assert_eq!(shocked.try_pinned_input("BETA"), Some(0.85));
    // And the base market is untouched by the scenario that read it.
    assert_eq!(market.try_pinned_input("BETA"), Some(0.85));
}

/// A declared security spread reaches the resolved discounting: the
/// same factors with the spread declared discount to base × spread, and
/// without it to the base alone.
#[test]
fn resolve_honours_a_declared_security_spread() {
    use crate::curves::discount::YieldCurve;
    use crate::curves::spread::FlatSpread;
    use crate::market::context::{CollateralSpec, RiskFactors};

    let spread_curve = Curve::FlatSpread(FlatSpread::new(r(), 0.0050).expect("well formed"));
    let market = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount_curve()))
        .with_security_spread("ACME-SR-2031", Arc::new(spread_curve));
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");

    let cash = CollateralSpec::Currency(usd());
    let plain = RiskFactors::discounted_by(&cash);
    let spreaded = RiskFactors::discounted_by(&cash).spread_by("ACME-SR-2031");

    let at = d(2031, 1, 1);
    let base: f64 = view
        .resolve(&plain)
        .expect("resolves")
        .disc
        .discount(at)
        .expect("prices");
    let with_spread: f64 = view
        .resolve(&spreaded)
        .expect("resolves")
        .disc
        .discount(at)
        .expect("prices");

    let tau = f64::from((at - r()).get_days()) / 365.0;
    let expected = base * (-0.0050_f64 * tau).exp();
    assert!(
        (with_spread - expected).abs() < 1e-12,
        "spreaded {with_spread} vs base × spread {expected}"
    );
    assert!(
        with_spread < base,
        "a positive spread must cheapen the bond"
    );
}

/// Declaring a spread the market does not hold fails loud, naming the key.
#[test]
fn a_missing_security_spread_fails_loud() {
    use crate::market::context::{CollateralSpec, RiskFactors};

    let market = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount_curve()));
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let cash = CollateralSpec::Currency(usd());
    let factors = RiskFactors::discounted_by(&cash).spread_by("NOWHERE");
    let err = view.resolve(&factors).expect_err("must not resolve");
    assert!(matches!(err, PricingError::MissingCurve { ref key, .. } if key.contains("NOWHERE")));
}

fn repo_curve() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(r(), &[(d(2027, 1, 1), 0.9950)])
            .expect("well formed"),
    )
}
fn survival() -> Survival {
    Survival::Isda(
        IsdaSurvival::new(
            r(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    )
}

fn annual(years: i32) -> Schedule {
    Schedule::builder(
        r(),
        d(2026 + years, 1, 1),
        Period::new(1, PeriodUnit::Year),
        center("USNY").as_ref(),
    )
    .build()
    .expect("a schedule")
}
fn terms(direction: Direction) -> LegTerms {
    LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency: usd(),
        direction,
        payment: PaymentRule::none(),
    }
}
fn eur_swap(rate: f64) -> VanillaSwap {
    let sched = annual(5);
    let terms = |direction| LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency: eur(),
        direction,
        payment: PaymentRule::none(),
    };
    VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), rate),
        ibor_leg(&sched, &terms(Direction::Pay), "EUR-ESTR", 1.0, 0.0),
        eur(),
        "EUR-ESTR",
        CollateralSpec::Currency(eur()),
    )
}

/// A two-currency market: USD and EUR rates complexes plus the EURUSD spot.
fn two_currency_market() -> MarketContext {
    MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount_curve()))
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(discount_curve()))
        .with_projection(IDX, Arc::new(projection_curve()))
        .with_projection("EUR-ESTR", Arc::new(projection_curve()))
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.08)]).expect("well formed"),
        )
}

/// A mixed-currency book converts through the lifted spot: the USD
/// total is the USD trade's NPV plus the EUR trade's NPV at 1.08, and a
/// single-currency book is numerically unchanged from the plain sum.
#[test]
fn a_mixed_currency_book_converts_before_summing() {
    use crate::trading::{Book, Trade};

    let m = two_currency_market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");

    let usd_npv: f64 = view
        .npv(&AnyInstrument::Vanilla(swap(0.030)))
        .expect("prices");
    let eur_npv: f64 = view
        .npv(&AnyInstrument::Vanilla(eur_swap(0.030)))
        .expect("prices");
    assert!(usd_npv != 0.0 && eur_npv != 0.0);

    let book = Book::new()
        .with(Trade::new(
            "USD-1",
            AnyInstrument::Vanilla(swap(0.030)),
            1.0,
        ))
        .with(Trade::new(
            "EUR-1",
            AnyInstrument::Vanilla(eur_swap(0.030)),
            1.0,
        ))
        .reporting_in(usd());
    let total: f64 = book.npv_with(&view).expect("prices");
    assert!(
        (total - (usd_npv + eur_npv * 1.08)).abs() < 1e-9,
        "total {total} vs {usd_npv} + {eur_npv} × 1.08"
    );

    // A single-currency book is the plain sum, unchanged.
    let single = Book::new()
        .with(Trade::new(
            "USD-1",
            AnyInstrument::Vanilla(swap(0.030)),
            1.0,
        ))
        .with(Trade::new(
            "USD-2",
            AnyInstrument::Vanilla(swap(0.032)),
            1.0,
        ));
    let got: f64 = single.npv_with(&view).expect("prices");
    let want: f64 = view
        .npv(&AnyInstrument::Vanilla(swap(0.030)))
        .expect("prices")
        + view
            .npv(&AnyInstrument::Vanilla(swap(0.032)))
            .expect("prices");
    assert_eq!(got, want);
}

/// A mixed book without the required spot fails
/// naming the pair, and one without a declared reporting currency fails
/// naming the two currencies. The free `npv` function refuses a mixed slice.
#[test]
fn mixed_currency_aggregation_fails_loud() {
    use crate::marketdata::MarketDataError;
    use crate::trading::{Book, Trade};

    // The market lacks the EURUSD spot.
    let m = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount_curve()))
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(discount_curve()))
        .with_projection(IDX, Arc::new(projection_curve()))
        .with_projection("EUR-ESTR", Arc::new(projection_curve()));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");

    let mixed = Book::new()
        .with(Trade::new(
            "USD-1",
            AnyInstrument::Vanilla(swap(0.030)),
            1.0,
        ))
        .with(Trade::new(
            "EUR-1",
            AnyInstrument::Vanilla(eur_swap(0.030)),
            1.0,
        ));

    let err = mixed
        .clone()
        .reporting_in(usd())
        .npv_with::<f64>(&view)
        .expect_err("no spot, no sum");
    // A conversion is per trade, so the refusal names the trade it failed on.
    assert_eq!(err.trade(), Some("EUR-1"));
    assert!(matches!(
        err.root(),
        PricingError::MarketData(MarketDataError::MissingFxRate { .. })
    ));

    let err = mixed
        .npv_with::<f64>(&view)
        .expect_err("no reporting currency");
    assert!(matches!(err, PricingError::MixedCurrencyBook { .. }));

    let err = npv(
        &m,
        &[
            AnyInstrument::Vanilla(swap(0.030)),
            AnyInstrument::Vanilla(eur_swap(0.030)),
        ],
    )
    .expect_err("the free sum has no reporting channel");
    assert!(matches!(err, PricingError::MixedCurrencyBook { .. }));
}

/// The conversion happens inside the lifted mode, so the aggregate
/// carries a nonzero sensitivity on the EURUSD spot's own axis.
#[test]
fn the_conversion_spot_carries_delta() {
    use crate::trading::{Book, Trade};

    let m = two_currency_market();
    let book = Book::new()
        .with(Trade::new(
            "USD-1",
            AnyInstrument::Vanilla(swap(0.030)),
            1.0,
        ))
        .with(Trade::new(
            "EUR-1",
            AnyInstrument::Vanilla(eur_swap(0.030)),
            1.0,
        ))
        .reporting_in(usd());
    let (total, risk) = book.risk_on(&m).expect("values and risks");
    assert!(total.is_finite());
    let fx_rows: Vec<_> = risk
        .entries()
        .iter()
        .filter(|e| matches!(e.id, MarketInputId::FxSpot { .. }))
        .collect();
    assert!(
        !fx_rows.is_empty(),
        "a converted book reported no FX delta at all"
    );
    for row in &fx_rows {
        assert!(row.value != 0.0, "an FX row with zero delta was collected");
    }
}

fn swap(rate: f64) -> VanillaSwap {
    let sched = annual(5);
    VanillaSwap::new(
        fixed_rate_leg(&sched, &terms(Direction::Receive), rate),
        ibor_leg(&sched, &terms(Direction::Pay), IDX, 1.0, 0.0),
        usd(),
        IDX,
        CollateralSpec::Currency(usd()),
    )
}
fn cds(spread: f64) -> CreditDefaultSwap {
    let sched = annual(5);
    CreditDefaultSwap {
        premium: fixed_rate_leg(&sched, &terms(Direction::Pay), spread),
        notional: NOTIONAL,
        effective: sched.dates[0],
        protection_grid: sched.dates.clone(),
        accrual_on_default: crate::instruments::credit::AccrualOnDefault::Proportional,
        upfront: 0.0,
        cash_settlement: None,
        fixed_recovery: Some(0.40),
        credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        currency: usd(),
        collateral: CollateralSpec::Currency(usd()),
    }
}

/// A market carrying every axis the products here read, plus a repo
/// curve no product reads — which is what makes the omission rule visible.
fn market() -> MarketContext {
    MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount_curve()))
        .with_projection(IDX, Arc::new(projection_curve()))
        .with_repo_curve("ACME-BOND", Arc::new(repo_curve()))
        .with_credit_curve(
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            Arc::new(survival()),
            Some(0.40),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.08)]).expect("well formed"),
        )
        .with_pinned_input("recovery:ACME", 0.40)
}

/// [`market`] with its discount curve read under `scheme` — the same
/// market, differing only in how it interpolates.
fn market_under(scheme: Interpolation) -> MarketContext {
    let Curve::Piecewise(base) = discount_curve() else {
        panic!("the fixture is a piecewise curve")
    };
    let curve = base
        .with_interpolation(scheme)
        .expect("the swept schemes carry usable parameters");
    market().with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(Curve::Piecewise(curve)),
    )
}

fn book() -> Vec<AnyInstrument> {
    vec![
        AnyInstrument::Vanilla(swap(0.030)),
        AnyInstrument::Vanilla(swap(0.035)),
        AnyInstrument::Cds(cds(0.0100)),
    ]
}

/// One risk pass over `book`, on a fresh tape.
fn risk(m: &MarketContext, book: &[AnyInstrument]) -> (f64, RiskVector) {
    let mut tape = Tape::<f64>::empty();
    risk_with(m, &mut tape, |view| {
        let mut total = Adjoint::from(0.0);
        for trade in book {
            total += view.npv(trade)?;
        }
        Ok(total)
    })
    .expect("the market answers every key")
}

// --- stored market -------------------------------------------------------

/// The stored market holds passive data and shares it.
///
/// The two halves matter separately. **Passive**: every parameter that comes
/// out of the store is an `f64`, so a stored market carries no tape handle
/// and no AD state to keep in step. **Shareable**: pinning one curve under
/// two roles shares one allocation, which is what makes a market cheap to
/// hold and cheap to hand to another thread.
#[test]
fn a_stored_market_is_passive_and_shared() {
    let shared = Arc::new(discount_curve());
    let m = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&shared))
        .with_projection(IDX, Arc::clone(&shared));
    // One allocation, two roles: the market added two handles, not two curves.
    assert_eq!(Arc::strong_count(&shared), 3);

    // Every stored parameter is an f64 — the type says it, and this says the
    // market can produce them without lifting anything.
    let stored: Vec<f64> = m.stored_parameters();
    assert_eq!(stored.len(), m.parameter_count());
    assert!(stored.iter().all(|x| x.is_finite()));
}

/// A market is `Send + Sync` and clones — three properties a shadow registry
/// behind a lock would not have.
#[test]
fn a_market_is_shareable_across_threads() {
    fn assert_shareable<T: Send + Sync + Clone>() {}
    assert_shareable::<MarketContext>();
}

// --- the lift ------------------------------------------------------------

/// Lifting neither mutates nor copies the stored market.
///
/// Asserted three ways, because "unchanged" is easy to claim: the market
/// compares equal to a pristine copy afterwards, the `Arc` refcount is where
/// it started (so no curve was cloned), and a value-only pass after the lift
/// produces the value it produced before.
#[test]
fn a_lift_leaves_the_stored_market_alone() {
    let shared = Arc::new(discount_curve());
    let m = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&shared))
        .with_projection(IDX, Arc::new(projection_curve()));
    let pristine = m.clone();
    let count_before = Arc::strong_count(&shared);
    let before = npv(
        &m,
        std::slice::from_ref(&AnyInstrument::Vanilla(swap(0.030))),
    )
    .expect("prices");

    {
        let mut lifted = m.lift::<Adjoint<f64>>();
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        lifted.register(&mut tape);
        let view = m.view(&lifted).expect("its own layout");
        let _ = view.npv(&swap(0.030)).expect("prices");
    }

    assert_eq!(m, pristine, "the lift wrote into the stored market");
    assert_eq!(
        Arc::strong_count(&shared),
        count_before,
        "the lift cloned a curve instead of borrowing it"
    );
    let after = npv(
        &m,
        std::slice::from_ref(&AnyInstrument::Vanilla(swap(0.030))),
    )
    .expect("prices");
    assert_eq!(before, after);
}

/// The passive lift borrows the storage: a value-only view resolves the very
/// curve the market holds, so pricing a book copies nothing.
#[test]
fn the_passive_lift_borrows_its_curves() {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let resolved = view
        .curve(&CurveId::Discount(CollateralSpec::Currency(usd())))
        .expect("pinned");
    let (stored, _) = m
        .curve(&CurveId::Discount(CollateralSpec::Currency(usd())))
        .expect("pinned");
    assert!(std::ptr::eq(resolved.storage(), stored.as_ref()));
}

// --- adjoint collection -------------------------------------------------

/// Risk comes back keyed by market input, and only for inputs that moved.
#[test]
fn risk_is_keyed_by_input_and_omits_zero_axes() {
    let m = market();
    let (_, risk) = risk(&m, &book());
    assert!(!risk.is_empty());

    for entry in risk.entries() {
        assert!(entry.value != 0.0, "a zero was emitted: {}", entry.id);
        match &entry.id {
            MarketInputId::CurveNode { curve, .. } | MarketInputId::CurveLevel { curve, .. } => {
                assert!(
                    matches!(
                        curve,
                        CurveId::Discount(_) | CurveId::Projection(_) | CurveId::Credit(_)
                    ),
                    "unexpected curve on the ladder: {curve}"
                );
            }
            other => panic!("unexpected key for this book: {other}"),
        }
    }

    // The repo curve is pinned and lifted, and no product reads it — so it
    // reports nothing at all rather than a ladder of structural zeroes.
    let repo = CurveId::Repo("ACME-BOND".to_owned());
    assert!(risk.on_curve(&repo).is_empty());
    // Same for the FX spot and the watched scalar: lifted, untouched, absent.
    assert!(
        risk.get(&MarketInputId::FxSpot {
            pair: CurrencyPair::new(eur(), usd())
        })
        .is_none()
    );
    assert!(
        risk.get(&MarketInputId::Exogenous {
            label: "recovery:ACME".to_owned()
        })
        .is_none()
    );
}

/// A pillar's key carries the date the curve stores for it, in the order the
/// lift installed it — so a row cannot be labelled with someone else's pillar.
#[test]
fn a_pillar_row_names_the_pillar_the_lift_installed() {
    let m = market();
    let (_, risk) = risk(&m, &book());
    let disc = CurveId::Discount(CollateralSpec::Currency(usd()));
    let dates: Vec<Date> = risk
        .on_curve(&disc)
        .iter()
        .filter_map(|e| e.id.date())
        .collect();
    let stored = [d(2027, 1, 1), d(2029, 1, 1), d(2031, 1, 1), d(2036, 1, 1)];
    assert!(!dates.is_empty());
    for date in &dates {
        assert!(
            stored.contains(date),
            "{date} is not a pillar of this curve"
        );
    }
}

// --- no shadow registry -------------------------------------------------

/// There is nothing to keep in step, so nothing can fall out of step.
///
/// Lifting a market builds no parallel registry of registered duplicates, no
/// per-curve deep copies and no memo maps. The evidence is behavioural: lifting
/// twice from one market produces two independent vectors that agree, the
/// market is untouched by either, and the second lift knows nothing about
/// the first — there is no memo for it to consult.
#[test]
fn lifting_twice_gives_independent_vectors_and_leaves_the_market_untouched() {
    let m = market();
    let pristine = m.clone();
    let (npv_a, risk_a) = risk(&m, &book());
    let (npv_b, risk_b) = risk(&m, &book());
    assert_eq!(npv_a, npv_b);
    assert_eq!(risk_a, risk_b);
    assert_eq!(m, pristine);

    // A lift's parameters are the caller's, not the market's: two lifts hold
    // two distinct vectors of the same stored numbers.
    let one = m.lift::<f64>();
    let two = m.lift::<f64>();
    assert_eq!(one.parameters(), two.parameters());
    assert!(!std::ptr::eq(one.parameters(), two.parameters()));
}

// --- one pass, one sweep, no tape growth --------------------------------

/// A book of three trades records **one** forward pass, not three.
///
/// Measured rather than asserted: if each trade opened its own recording,
/// the tape would have been cleared between them and the final statement
/// count would reflect only the last trade. It reflects all three.
#[test]
fn a_book_records_one_forward_pass() {
    let m = market();
    let one = statements_for(&m, &book()[..1]);
    let three = statements_for(&m, &book());
    assert!(
        three > one,
        "three trades recorded {three} statements against one trade's {one} — \
         the recording was restarted per trade"
    );
}

/// The statement count left on the tape by one risk pass.
fn statements_for(m: &MarketContext, book: &[AnyInstrument]) -> usize {
    let mut tape = Tape::<f64>::empty();
    risk_with(m, &mut tape, |view| {
        let mut total = Adjoint::from(0.0);
        for trade in book {
            total += view.npv(trade)?;
        }
        Ok(total)
    })
    .expect("prices");
    tape.statement_count()
}

/// Repeated valuations on one tape allocate no further tape memory.
///
/// The first pass sizes the buffers; every pass after it reuses them, which
/// is what `Tape::record` clearing rather than reallocating buys. A steady
/// state that still grew would mean the pass was leaking recordings.
#[test]
fn repeated_valuations_do_not_grow_the_tape() {
    let m = market();
    let b = book();
    let mut tape = Tape::<f64>::empty();
    let run = |tape: &mut Tape<f64>| {
        risk_with(&m, tape, |view| {
            let mut total = Adjoint::from(0.0);
            for trade in &b {
                total += view.npv(trade)?;
            }
            Ok(total)
        })
        .expect("prices")
    };
    let (npv1, risk1) = run(&mut tape);
    let after_first = tape.memory_bytes();
    let (npv2, risk2) = run(&mut tape);
    let after_second = tape.memory_bytes();
    let (npv3, risk3) = run(&mut tape);

    assert_eq!(
        after_second, after_first,
        "the second pass grew the tape from {after_first} to {after_second} bytes"
    );
    assert_eq!(tape.memory_bytes(), after_second);
    // And reuse changes nothing about the answer.
    assert_eq!(npv1, npv2);
    assert_eq!(npv2, npv3);
    assert_eq!(risk1, risk2);
    assert_eq!(risk2, risk3);
}

// --- a passive kernel records nothing -----------------------------------

/// A passive valuation inside an open recording leaves the statement count
/// **exactly** unchanged.
///
/// No runtime deactivation guard is needed. There is no mechanism to switch: the passive lift
/// produces `f64`, and an `f64` has nothing to record. The count is compared
/// for equality rather than for a bound, because "almost nothing" would be a
/// different claim.
#[test]
fn a_passive_pass_inside_a_recording_records_nothing() {
    let m = market();
    let b = book();
    let mut tape = Tape::<f64>::empty();
    let mut lifted = m.lift::<Adjoint<f64>>();
    let _rec = tape.record();
    lifted.register(&mut tape);
    let view = m.view(&lifted).expect("its own layout");

    // Something active first, so the count is not trivially zero.
    let _active = view.npv(&b[0]).expect("prices");
    let before = tape.statement_count();

    // A whole book valued passively, against the same stored market.
    let passive = npv(&m, &b).expect("prices");
    assert!(passive.is_finite());

    assert_eq!(
        tape.statement_count(),
        before,
        "a value-only pass recorded onto the open tape"
    );
}

// --- unreportable risk fails loud ---------------------------------------

/// A market input that reached the read-back unregistered is named, not
/// zeroed.
///
/// The failure this guards against is the quiet one: a ladder that reports
/// `0.0` for an axis nobody registered looks exactly like a ladder for a
/// portfolio with no exposure there, and a desk reading it hedges nothing.
#[test]
fn an_unlifted_input_is_named_rather_than_zeroed() {
    let m = market();
    let lifted = m.lift::<Adjoint<f64>>(); // deliberately never registered
    let mut tape = Tape::<f64>::empty();
    let _rec = tape.record();
    let view = m.view(&lifted).expect("its own layout");
    let err = view
        .collect_adjoints(&tape)
        .expect_err("nothing here can report");
    let RiskError::Unlifted { input } = &err else {
        panic!("expected an unlifted refusal, got {err:?}");
    };
    // The message names the input, which is the whole point of the arm.
    assert!(format!("{err}").contains(&input.to_string()));
}

/// A market reports or refuses according to the schemes its own curves
/// carry — not according to what the scheme set contains.
///
/// Every scheme records today: the piecewise-linear schemes and the
/// interpolating splines are linear in their ordinates, and the monotone
/// splines solve their shape in the mode. So the same market under every
/// scheme reports; the refusal plumbing stays for a scheme that cannot.
#[test]
fn a_market_under_every_scheme_reports() {
    for scheme in Interpolation::ALL {
        let m = market_under(scheme);
        let lifted = m.lift::<Adjoint<f64>>();
        let view = m.view(&lifted).expect("its own layout");
        assert!(view.refusal().is_none(), "{scheme} made the market refuse");
    }
}

// --- axes do not leak ---------------------------------------------------

/// A rate measure over a book carrying credit exposure sums rate axes only,
/// and the credit exposure is still reportable under its own measure.
#[test]
fn a_rate_measure_excludes_credit_and_credit_is_still_reportable() {
    let m = market();
    let (_, risk) = risk(&m, &book());

    let rate = risk.total_on(RiskAxis::Rate);
    let credit = risk.total_on(RiskAxis::Credit);
    assert!(rate != 0.0, "this book has rate exposure");
    assert!(credit != 0.0, "this book has credit exposure");

    // Not "unsupported" — a value, on its own axis.
    assert!(risk.axes().contains(&RiskAxis::Rate));
    assert!(risk.axes().contains(&RiskAxis::Credit));

    // The rate total is exactly the sum of the rate rows, and no credit row
    // is among them.
    let rate_rows: f64 = risk.on_axis(RiskAxis::Rate).iter().map(|e| e.value).sum();
    assert_eq!(rate, rate_rows);
    for entry in risk.on_axis(RiskAxis::Rate) {
        assert!(!matches!(entry.id.curve(), Some(CurveId::Credit(_))));
    }
    // And the two partitions do not overlap.
    assert_eq!(
        risk.on_axis(RiskAxis::Rate).len() + risk.on_axis(RiskAxis::Credit).len(),
        risk.len(),
        "this book's ladder should be rate rows and credit rows and nothing else"
    );
}

// --- concurrency ---------------------------------------------------------

/// Two threads lifting one stored market produce the vectors each would
/// produce alone.
///
/// Nothing is shared but the immutable market, and neither thread writes to
/// it: the handles live in each thread's own lifted vector, and the tape is
/// thread-local. That is the whole argument, and this measures it.
#[test]
fn concurrent_lifts_do_not_interfere() {
    let m = Arc::new(market());
    let alone = risk(&m, &book());

    let handles: Vec<_> = (0..4)
        .map(|_| {
            let m = Arc::clone(&m);
            std::thread::spawn(move || risk(&m, &book()))
        })
        .collect();
    for h in handles {
        let together = h.join().expect("no thread panicked");
        assert_eq!(together.0, alone.0);
        assert_eq!(together.1, alone.1);
    }
    // And the market they shared is unchanged.
    assert_eq!(risk(&m, &book()), alone);
}

/// A market with nothing in it lifts to nothing, and the layout still lines
/// up — the degenerate case a span walk is easiest to get wrong on.
#[test]
fn an_empty_market_lifts_to_an_empty_vector() {
    let m = MarketContext::new(r());
    let lifted: LiftedMarket<f64> = m.lift();
    assert!(lifted.is_empty());
    assert_eq!(m.parameter_count(), 0);
    let view = m.view(&lifted).expect("its own layout");
    let err = view
        .curve(&CurveId::Discount(CollateralSpec::Currency(usd())))
        .expect_err("holds no curve");
    assert!(matches!(err, PricingError::MissingCurve { .. }));
}

/// Every span's labels line up with the parameters it covers.
///
/// The invariant the read-back rests on: the walk that lays the vector out
/// is the walk that labels it, and if an input ever labelled more or fewer
/// than it lifted a row would carry somebody else's pillar. Checked per
/// input rather than in total, so an over-count in one cannot be cancelled
/// by an under-count in the next.
#[test]
fn every_span_labels_exactly_its_own_parameters() {
    let m = full_market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let mut covered = 0;
    let mut inputs = m.inputs();
    for span in lifted.spans.iter() {
        let input = inputs.next().expect("one input per span");
        assert_eq!(
            input.source(),
            span.source,
            "the walk and the layout disagree"
        );
        let labels = input.labels();
        assert_eq!(
            labels.len(),
            span.len,
            "{:?} lifted {} parameters and labelled {}",
            span.source,
            span.len,
            labels.len()
        );
        covered += span.len;
    }
    assert!(inputs.next().is_none(), "an input without a span");
    assert_eq!(covered, lifted.len());
    assert_eq!(view.input_ids().len(), lifted.len());
}

/// The spans cover the vector exactly once, in order.
#[test]
fn the_spans_tile_the_lifted_vector() {
    let m = market();
    let lifted = m.lift::<f64>();
    let mut next = 0;
    for span in lifted.spans.iter() {
        assert_eq!(span.start, next, "a gap or an overlap at {:?}", span.source);
        next += span.len;
    }
    assert_eq!(next, lifted.len());
    // And the two storeless sources are always present, even when empty,
    // so a market that later gains a fixing does not gain a span order.
    for source in [InputId::Fixings, InputId::Fx] {
        assert!(lifted.spans.iter().any(|s| s.source == source));
    }
}

/// A term's position in the store is its span's index, and the fixings'
/// and FX spots' spans follow: resolution reads the span there, and it
/// is the one a scan by key finds.
#[test]
fn a_terms_position_is_its_span() {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let ids: Vec<CurveId> = m.state.terms.keys().cloned().collect();
    assert!(ids.len() > 1, "the fixture holds several terms");
    for id in &ids {
        let key = id.as_ref();
        let (at, _) = m.state.terms.position_ref(key).expect("held");
        let scanned = view.slice_for(SourceRef::Term(key)).expect("a span");
        let indexed = view.term_slice(at, key).expect("a span");
        assert!(std::ptr::eq(scanned, indexed), "{id}");
        // A wrong position falls back to the scan rather than reading
        // another term's parameters.
        let other = (at + 1) % ids.len();
        let fallback = view.term_slice(other, key).expect("a span");
        assert!(std::ptr::eq(scanned, fallback), "{id}");
    }
    // The fixings and the FX spots follow the terms.
    for (indexed, source) in [
        (view.fixings_slice(), SourceRef::Fixings),
        (view.fx_slice(), SourceRef::Fx),
    ] {
        let scanned = view.slice_for(source).expect("always laid down");
        assert!(std::ptr::eq(scanned, indexed), "{source:?}");
    }
}

/// The marks are walked last, so a market that gains one — a floor, a
/// correlation, an exogenous scalar — leaves every term, vol and
/// observation span where it was; only the marks' own order can move,
/// and an exogenous scalar, last in it, moves nothing at all. So the
/// exogenous scalars need no always-present span: their position protects
/// nothing.
#[test]
fn gaining_a_mark_moves_no_other_input() {
    let before = full_market();
    let lifted_before = before.lift::<f64>();
    let outside_marks = |spans: &[Span]| -> Vec<Span> {
        spans
            .iter()
            .filter(|s| !matches!(s.source, InputId::Mark(_)))
            .cloned()
            .collect()
    };
    let fixed = outside_marks(&lifted_before.spans);
    assert!(
        fixed.len() + 1 == lifted_before.spans.len(),
        "the fixture holds exactly one mark, its watched recovery"
    );

    // A floor sorts before the fixture's exogenous mark, so it is the
    // harder case: the marks reorder among themselves, nothing else does.
    let with_floor = before
        .clone()
        .with_recovery_floor("CDX.IG.46v1".parse().unwrap(), 0.05)
        .expect("in range");
    let lifted_floor = with_floor.lift::<f64>();
    assert_eq!(
        outside_marks(&lifted_floor.spans),
        fixed,
        "a term, vol or observation span moved when a mark was pinned"
    );
    assert_eq!(
        &lifted_floor.values[..fixed.iter().map(|s| s.len).sum::<usize>()],
        &lifted_before.values[..fixed.iter().map(|s| s.len).sum::<usize>()],
    );
    assert!(
        lifted_floor.spans[fixed.len()..]
            .iter()
            .all(|s| matches!(s.source, InputId::Mark(_))),
        "the marks follow every other input"
    );

    // An exogenous scalar is last in the marks' order: pinning one moves
    // no span at all, and appends its own.
    let watching = before.clone().with_pinned_input("shock:alpha", 0.5);
    let lifted_watching = watching.lift::<f64>();
    let kept = lifted_before.spans.len();
    assert_eq!(&lifted_watching.spans[..kept], &lifted_before.spans[..]);
    assert_eq!(
        &lifted_watching.values[..lifted_before.values.len()],
        &lifted_before.values[..]
    );
    assert_eq!(lifted_watching.spans.len(), kept + 1);
}

// --- one order ----------------------------------------------------------

fn inflation() -> Inflation {
    Inflation::Piecewise(
        PiecewiseInflation::new(
            r(),
            &[(d(2027, 1, 1), 312.0), (d(2029, 1, 1), 330.0)],
            LevelInterpolation::Linear,
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    )
}
fn vol_surface() -> FxVolSurface {
    FxVolSurface::new(
        CurrencyPair::new(eur(), usd()),
        DeltaConvention::Fwd,
        r(),
        vec![
            (
                d(2026, 7, 1),
                FxVolSmile::from_quotes(0.10, 0.02, 0.004).expect("well formed"),
            ),
            (
                d(2027, 1, 1),
                FxVolSmile::from_quotes(0.11, 0.015, 0.005).expect("well formed"),
            ),
        ],
    )
    .expect("well formed")
}

/// A market with every kind of input populated — two discount curves so a
/// keyed store with more than one entry is exercised — which is what makes
/// an alignment check mean something: every arm of the walk contributes.
fn full_market() -> MarketContext {
    market()
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(discount_curve()))
        .with_security_spread("ACME-SEC", Arc::new(repo_curve()))
        .with_inflation_curve("US-CPI", Arc::new(inflation()))
        .with_fixings(
            FixingStore::from_observations(&[
                (IDX, d(2025, 12, 1), 0.0310),
                (IDX, d(2025, 12, 31), 0.0315),
            ])
            .expect("well formed"),
        )
        .with_fx_vols(vol_surface())
}

/// A recipe records how a curve **would** be built. Nothing the lift reads
/// is a recipe, so carrying one moves no parameter, no span and no value.
///
/// Stated as four separate equalities rather than one, because they fail
/// independently: a recipe could contribute a parameter (count), or none but
/// shift the walk order (layout), or neither and still perturb the numbers
/// (values) or the labels risk is read back under (ids).
#[test]
fn recipes_do_not_move_the_lifted_vector() {
    let bare = full_market();
    let with_recipes = full_market().with_recipes(CurveRecipes::with_defaults());

    assert_eq!(
        bare.parameter_count(),
        with_recipes.parameter_count(),
        "a recipe contributed a lifted parameter"
    );
    assert_eq!(
        *bare.spans(),
        *with_recipes.spans(),
        "a recipe moved the span layout"
    );
    assert_eq!(
        bare.stored_parameters(),
        with_recipes.stored_parameters(),
        "a recipe moved the lifted values"
    );

    let ids_of = |m: &MarketContext| {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("its own layout");
        view.input_ids()
    };
    assert_eq!(
        ids_of(&bare),
        ids_of(&with_recipes),
        "a recipe moved the labels risk is read back under"
    );

    // Not merely equal in shape: a lift taken from one is accepted by the
    // other, which is the identity check `view` itself performs.
    let lifted = bare.lift::<f64>();
    assert!(with_recipes.view(&lifted).is_ok());
}

/// The key a trade declares is the key a recipe is found by — one type, one
/// spelling, no translation step.
///
/// The declaration and the recipe registry are keyed by the one
/// `CollateralSpec` type, which is what lets this lookup be written at all.
#[test]
fn a_recipe_is_found_by_the_key_a_trade_declares() {
    let usd = CollateralSpec::Currency(usd());
    let market = full_market().with_recipes(CurveRecipes::with_defaults());

    // Exactly what a product reports, reached the way resolution reaches it.
    let factors = RiskFactors::discounted_by(&usd);
    let recipe = market
        .try_recipe(factors.discount)
        .expect("the shipped base carries USD");
    assert_eq!(recipe.currency(), "USD");
}

/// A key naming no currency pair has no recipe, and says so rather than
/// failing: a caller may pin a curve under any label, and the recipe
/// registry is keyed by currency pairs.
#[test]
fn a_key_naming_no_currency_pair_has_no_recipe() {
    let market = full_market().with_recipes(CurveRecipes::with_defaults());
    let agreement = CollateralSpec::Named("CSA-ACME-2026".to_owned());
    assert!(market.try_recipe(&agreement).is_none());
}

/// An overlay shadows the shipped base for its own key, and the base is
/// untouched: a second market built from the defaults still resolves the
/// original.
#[test]
fn an_overlay_shadows_the_base_without_mutating_it() {
    let usd = CollateralSpec::Currency(usd());
    let mut overlaid = CurveRecipes::with_defaults();
    overlaid
        .insert(usd.clone(), CurveRecipe::new("USD"))
        .expect("an own key takes a projection-free recipe");

    let shadowed = full_market().with_recipes(overlaid);
    let shipped = full_market().with_recipes(CurveRecipes::with_defaults());

    let overlaid_recipe = shadowed.try_recipe(&usd).expect("the overlay");
    let base_recipe = shipped.try_recipe(&usd).expect("the base");
    assert!(
        overlaid_recipe.discount().is_empty(),
        "the overlay was not the recipe resolved"
    );
    assert!(
        !base_recipe.discount().is_empty(),
        "the base was mutated by an overlay on another market"
    );
}

/// A missing curve stays missing, even where the market knows how it would
/// be built.
///
/// This is the load-bearing refusal. Resolution happens **downstream of the
/// lift**, and the lift's `Span` layout is already fixed by then — a curve
/// built here would be covered by no span, so the reverse sweep would
/// collect no adjoint for it. The valuation would be right and the risk
/// silently zero. A recipe may be *named* by the failure; it may not be
/// acted on.
#[test]
fn a_missing_curve_with_a_recipe_still_fails() {
    let eur = CollateralSpec::Currency(eur());
    // A market that carries the recipe for EUR but no EUR curve.
    let market = market().with_recipes(CurveRecipes::with_defaults());
    assert!(
        market.try_recipe(&eur).is_some(),
        "the fixture must know how the missing curve would be built"
    );

    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("its own layout");
    let factors = RiskFactors::discounted_by(&eur);
    let err = view
        .resolve(&factors)
        .expect_err("a curve the market does not hold cannot resolve");
    assert!(
        matches!(err, PricingError::MissingCurve { .. }),
        "resolution built a curve from a recipe instead of failing: {err:?}"
    );

    // And the lift is what it was: nothing was added to the vector.
    assert_eq!(market.parameter_count(), lifted.values.len());
}

/// The failure tells a misspelling from an uncalibrated curve.
///
/// The held keys answer *"did I spell it wrong?"*. Where the
/// market carries a recipe for the key, the answer is *no* — the key is
/// right and the curve was never calibrated — and the message says how it
/// would be built. Where it carries none, the message names no recipe.
#[test]
fn a_recipe_distinguishes_an_uncalibrated_curve_from_a_misspelling() {
    let eur = CollateralSpec::Currency(eur());
    let factors = RiskFactors::discounted_by(&eur);

    let with_recipes = market().with_recipes(CurveRecipes::with_defaults());
    let lifted = with_recipes.lift::<f64>();
    let view = with_recipes.view(&lifted).expect("its own layout");
    let named = view
        .resolve(&factors)
        .expect_err("no EUR curve")
        .to_string();
    assert!(
        named.contains("a recipe for it is"),
        "the failure did not name the recipe: {named}"
    );
    assert!(named.contains("EUR"), "{named}");

    // A bare market carries the base, so it names the recipe too.
    let bare = market();
    let lifted = bare.lift::<f64>();
    let view = bare.view(&lifted).expect("its own layout");
    let on_bare = view
        .resolve(&factors)
        .expect_err("no EUR curve")
        .to_string();
    assert!(on_bare.contains("a recipe for it is"), "{on_bare}");

    // A key no recipe is registered under: the message names no recipe.
    let acme = CollateralSpec::Named("CSA-ACME-2026".to_owned());
    let plain = view
        .resolve(&RiskFactors::discounted_by(&acme))
        .expect_err("no curve under the CSA")
        .to_string();
    assert!(
        !plain.contains("a recipe"),
        "a key with no recipe named one: {plain}"
    );
}

/// A key naming no currency pair names no recipe in the failure either,
/// even where the market carries the shipped base.
#[test]
fn a_failure_on_an_unpaired_key_names_no_recipe() {
    let agreement = CollateralSpec::Named("CSA-ACME-2026".to_owned());
    let factors = RiskFactors::discounted_by(&agreement);
    let m = market().with_recipes(CurveRecipes::with_defaults());
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let message = view
        .resolve(&factors)
        .expect_err("no such curve")
        .to_string();
    assert!(!message.contains("a recipe"), "{message}");
}

/// A quoted futures price reads back, is one lifted input on the
/// futures-price axis, lists under its own kind, and a price that is not
/// finite and positive is refused.
#[test]
fn a_quoted_future_price_is_one_input_on_its_own_axis() {
    use crate::market::risk::{RiskAxis, axis_of};
    use crate::statics::listed_future::ListedFutureId;
    let contract: ListedFutureId = "CBOT-ZN-2026-12".parse().expect("spelled");
    let m = market()
        .with_future_price(contract.clone(), 111.25)
        .expect("a price");
    assert_eq!(m.future_price(&contract), Some(111.25));
    assert!(
        m.contents()
            .contains(&("future_price", "CBOT-ZN-2026-12".to_owned()))
    );
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let on_axis: Vec<MarketInputId> = view
        .input_ids()
        .into_iter()
        .filter(|id| axis_of(id) == Some(RiskAxis::FuturePrice))
        .collect();
    assert_eq!(
        on_axis,
        vec![MarketInputId::FuturePrice {
            contract: contract.clone()
        }]
    );
    assert_eq!(view.future_price(&contract).expect("held"), 111.25);
    let other: ListedFutureId = "EUREX-FGBL-2026-12".parse().expect("spelled");
    assert!(matches!(
        view.future_price(&other),
        Err(PricingError::MissingFuturePrice { .. })
    ));
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(market().with_future_price(contract.clone(), bad).is_err());
    }
}

/// A quoted equity spot reads back, is one lifted input on the equity
/// axis, and a spot that is not finite and positive is refused.
#[test]
fn a_quoted_equity_spot_is_one_input_on_the_equity_axis() {
    use crate::market::risk::{RiskAxis, axis_of};
    let m = market().with_equity_spot("ACME", 101.5).expect("a spot");
    assert_eq!(m.equity_spot("ACME"), Some(101.5));
    assert!(m.contents().contains(&("equity_spot", "ACME".to_owned())));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let on_axis: Vec<MarketInputId> = view
        .input_ids()
        .into_iter()
        .filter(|id| axis_of(id) == Some(RiskAxis::Equity))
        .collect();
    assert_eq!(
        on_axis,
        vec![MarketInputId::EquitySpot {
            name: "ACME".to_owned()
        }]
    );
    assert_eq!(view.equity_spot("ACME").expect("held"), 101.5);
    assert!(matches!(
        view.equity_spot("OTHER"),
        Err(PricingError::MissingEquitySpot { .. })
    ));
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(market().with_equity_spot("ACME", bad).is_err());
    }
}

/// A market with every store filled lists every pinned identifier exactly
/// once, under the kind that names the builder verb which filled it.
#[test]
fn a_full_market_lists_every_identifier_once() {
    let m = full_market();
    let rows = m.contents();

    let kinds: std::collections::BTreeSet<&str> = rows.iter().map(|(kind, _)| *kind).collect();
    for expected in [
        "discount",
        "projection",
        "security-spread",
        "inflation",
        "fixing",
    ] {
        assert!(kinds.contains(expected), "no {expected} row in {rows:?}");
    }

    // Every row is distinct: a listing that named one thing twice would be
    // ambiguous to address by.
    let mut seen = rows.clone();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), rows.len(), "a row appears twice in {rows:?}");

    // The two fixings the fixture pins are one row each, because each is
    // separately addressable.
    assert_eq!(rows.iter().filter(|(k, _)| *k == "fixing").count(), 2);
}

/// An empty market lists nothing — not even its date, which is a property
/// of the listing rather than an entry in it.
#[test]
fn an_empty_market_lists_nothing() {
    assert!(MarketContext::new(r()).contents().is_empty());
}

/// The listing comes off the same walk the lift reads, so it cannot fall
/// behind the stores.
///
/// This is the drift check: every input the lift enumerates contributes at
/// least one row unless it is genuinely empty, so a store filled by a
/// builder cannot be invisible here. `Input::contents` is an exhaustive
/// match, so adding a store without an arm is a compile error — this
/// catches the other direction, an arm that returns nothing for a store
/// that holds something.
#[test]
fn every_non_empty_input_contributes_a_row() {
    let m = full_market();
    for input in m.inputs() {
        let rows = input.contents();
        assert!(
            !rows.is_empty() || input.parameter_count() == 0,
            "an input holding {} parameters listed no row",
            input.parameter_count()
        );
    }
}

/// Every row the listing prints is one `has` answers `true` for, and its
/// kind is a [`MarketKind`](super::context::MarketKind): the vocabulary and
/// the walk name the same kinds, so a kind the walk gains without a member
/// fails here by name.
#[test]
fn every_listed_row_is_one_has_answers_for() {
    for m in [full_market(), every_store_market()] {
        for (kind, key) in m.contents() {
            let held = m
                .has_spelled(kind, &key)
                .unwrap_or_else(|e| panic!("the listing printed a kind `has` refuses: {e}"));
            assert!(held, "has({kind:?}, {key:?}) is false for a listed row");
        }
    }
}

/// A kind the listing can never print is refused naming the kinds, where an
/// absent key of a real kind is `false`; separators and case in a kind are
/// not significant.
#[test]
fn has_refuses_a_kind_that_is_not_one() {
    let m = full_market();
    let err = m.has_spelled("discout", "USD").expect_err("not a kind");
    let text = err.to_string();
    assert!(
        text.contains("discout") && text.contains("discount"),
        "{text}"
    );
    assert_eq!(m.has_spelled("swaption_vol", "ZZZ"), Ok(false));
    assert_eq!(
        m.has_spelled("security_spread", "none"),
        m.has_spelled("security-spread", "none")
    );
    assert_eq!(m.has_spelled("Discount", "ZZZ"), Ok(false));
}

/// Every curve-shaped row is **addressable**: its key parses back to a
/// `CurveId` the market answers under.
///
/// This is what makes the listing usable rather than merely readable. A row
/// a caller cannot turn back into a lookup is a fact about the market they
/// can see and not act on, and the failure would be silent — the spelling
/// would look right.
#[test]
fn every_listed_curve_row_addresses_the_curve_it_names() {
    let m = full_market();
    let curve_kinds = ["discount", "projection", "repo", "security-spread"];

    let mut checked = 0;
    for (kind, key) in m.contents() {
        if !curve_kinds.contains(&kind) {
            continue;
        }
        let spelled = format!("{kind}({key})");
        let id: CurveId = spelled.parse().unwrap_or_else(|e| {
            panic!("the listing emitted {spelled:?}, which does not parse: {e}")
        });
        assert!(
            m.curve(&id).is_some(),
            "{key} parses to {id} but the market answers no curve under it"
        );
        // And the round trip is stable: the id prints back as the row.
        assert_eq!(id.to_string(), spelled);
        checked += 1;
    }
    assert!(
        checked >= 2,
        "the fixture exercised only {checked} curve rows"
    );
}

/// A curve read back carries the ladder it was pinned with, and a bare pin
/// answers "held, with no ladder" — which is not the same as "not held".
#[test]
fn a_read_back_curve_carries_its_provenance() {
    let usd = CollateralSpec::Currency(usd());
    let id = CurveId::Discount(usd.clone());
    let curve = discount_curve();
    let ladder = Arc::new(ladder_for(&curve));

    let calibrated = market().with_discount(
        usd.clone(),
        PinnedCurve::from(Arc::new(curve))
            .with_provenance(Arc::clone(&ladder))
            .expect("a matching ladder"),
    );
    let (_, provenance) = calibrated.curve(&id).expect("held");
    assert!(
        provenance.is_some(),
        "the ladder did not survive the read-back"
    );

    let bare = market().with_discount(usd, Arc::new(discount_curve()));
    let (_, none) = bare.curve(&id).expect("held");
    assert!(none.is_none(), "a bare pin invented a ladder");

    // Not held at all is a third answer.
    assert!(
        bare.curve(&CurveId::Projection("NOWHERE".to_owned()))
            .is_none()
    );
}

/// Recipes are not contents. They describe curves the market does **not**
/// hold, so listing them among the stored inputs would answer a different
/// question from the one asked.
#[test]
fn recipes_are_not_contents() {
    let bare = full_market();
    let with_recipes = full_market().with_recipes(CurveRecipes::with_defaults());
    assert_eq!(bare.contents(), with_recipes.contents());
    assert!(!with_recipes.recipe_keys().is_empty());
}

/// Every watched label is discoverable, and each is `pinned_input`-able by the
/// name the listing gives.
#[test]
fn every_watched_label_is_discoverable() {
    let m = full_market()
        .with_pinned_input("HW-USD-SIGMA", 0.012)
        .with_pinned_input("HW-USD-MEAN-REVERSION", 0.03);
    let labels = m.watched_labels();
    // `recovery:ACME` is there too: a credit pin's market recovery is
    // stored as an exogenous label, so it is watched like any other.
    for pinned in ["HW-USD-MEAN-REVERSION", "HW-USD-SIGMA", "recovery:ACME"] {
        assert!(labels.contains(&pinned), "{pinned} missing from {labels:?}");
    }

    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    for label in &labels {
        assert!(
            view.pinned_input(label).is_some(),
            "{label} is listed but unwatched"
        );
    }
    // And the same labels reach a caller through the one listing.
    let listed: Vec<String> = m
        .contents()
        .into_iter()
        .filter(|(kind, _)| *kind == "watched")
        .map(|(_, key)| key)
        .collect();
    assert_eq!(listed, labels);
}

/// A resolved view carries the declaration it was resolved for, and that
/// declaration is the trade's own.
///
/// The book's table is keyed by exactly this. Holding the key beside the
/// view rather than inside it would make two things that must agree into
/// two things kept in step by hand.
#[test]
fn a_view_carries_the_declaration_it_was_resolved_for() {
    let usd = CollateralSpec::Currency(usd());
    let m = full_market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");

    let factors = RiskFactors::discounted_by(&usd);
    let resolved = view.resolve(&factors).expect("the market holds USD");
    assert_eq!(resolved.factors, factors);
    assert_eq!(resolved.as_of, m.reference_date());
}

/// Carrying the declaration does not make it mode-parameterized.
///
/// `RiskFactors` has no scalar parameter and never will: a declaration that
/// changed with the pricing mode would not be a declaration. One trade
/// resolved at two modes therefore yields two views carrying **equal**
/// declarations, each equal to what the trade itself reports.
#[test]
fn one_trade_at_two_modes_carries_one_declaration() {
    let usd = CollateralSpec::Currency(usd());
    let m = full_market();
    let declared = RiskFactors::discounted_by(&usd);

    let passive = m.lift::<f64>();
    let at_f64 = m
        .view(&passive)
        .expect("layout")
        .resolve(&declared)
        .expect("resolves");

    let mut tape = Tape::<f64>::empty();
    let mut active = m.lift::<Adjoint<f64>>();
    active.register(&mut tape);
    let at_areal = m
        .view(&active)
        .expect("layout")
        .resolve(&declared)
        .expect("resolves");

    assert_eq!(at_f64.factors, at_areal.factors);
    assert_eq!(at_f64.factors, declared);
    assert_eq!(at_f64.as_of, at_areal.as_of);
}

/// The recipes a market carries are not the state a lift reads, so two
/// markets differing only in them are the same market — the same ground
/// provenance and the derived layout are excluded on.
#[test]
fn recipes_do_not_make_two_equal_markets_unequal() {
    let bare = full_market();
    let mut overlay = CurveRecipes::with_defaults();
    overlay
        .insert(
            CollateralSpec::Currency("RON".parse().unwrap()),
            CurveRecipe::new("RON"),
        )
        .unwrap();
    let with_overlay = full_market().with_recipes(overlay);
    assert_eq!(bare, with_overlay);

    // And the recipes are genuinely there to be told apart by, so the
    // equality is a decision rather than an accident of an empty field:
    // the bare market carries the base, the other one key more.
    assert!(!bare.recipe_keys().is_empty());
    assert_eq!(
        with_overlay.recipe_keys().len(),
        bare.recipe_keys().len() + 1
    );
}

/// Every span's slice of the lifted vector is the parameters of the input
/// the span names — read back independently through that input's own
/// accessor, not through the lift.
///
/// The tiling test cannot see this: reorder the layout walk without the
/// value walk and the spans still tile, but a projection curve is handed
/// the repo strip's numbers. Bit-identical, because the lift converts and
/// never computes.
#[test]
fn every_span_holds_the_parameters_of_the_input_it_names() {
    let m = full_market();
    let lifted = m.lift::<f64>();
    m.view(&lifted).expect("its own layout");

    let flatten_curve = |c: &Curve| -> Vec<f64> {
        c.parameter_owners()
            .iter()
            .flat_map(|o| o.parameters().iter().copied())
            .collect()
    };
    let mut kinds_seen = std::collections::BTreeSet::new();
    for span in lifted.spans.iter() {
        let expected: Vec<f64> = match &span.source {
            InputId::Term(id) => {
                match id {
                    CurveId::Credit(_) => kinds_seen.insert("credit".to_owned()),
                    CurveId::Inflation(_) => kinds_seen.insert("inflation".to_owned()),
                    rate_role => {
                        kinds_seen.insert(format!("{:?}", std::mem::discriminant(rate_role)))
                    }
                };
                match m.state.terms.get_by(|k| k.cmp(id)).expect("stored") {
                    Term::Rate(_) | Term::RepoSpread { .. } => {
                        flatten_curve(m.term(id.as_ref(), Term::rate).expect("stored"))
                    }
                    Term::Survival(e) => e
                        .curve
                        .parameter_owners()
                        .iter()
                        .flat_map(|o| o.parameters().iter().copied())
                        .collect(),
                    Term::Inflation(c) => c.parameters().to_vec(),
                    Term::DiscountRatio { .. } => Vec::new(),
                }
            }
            InputId::Mark(id) => {
                kinds_seen.insert(id.kind().to_owned());
                let mut out = Vec::new();
                m.state
                    .marks
                    .get_by(|k| k.cmp(id))
                    .expect("stored")
                    .extend_into(&mut out);
                out
            }
            InputId::Recovery(entity) => {
                kinds_seen.insert("recovery".to_owned());
                vec![
                    m.credit_curve(entity)
                        .ok()
                        .and_then(|(_, r)| r)
                        .expect("a lifted recovery"),
                ]
            }
            InputId::Fixings => {
                kinds_seen.insert("fixings".to_owned());
                m.state.observations.fixings.parameters().to_vec()
            }
            InputId::Fx => {
                kinds_seen.insert("fx".to_owned());
                m.state.observations.fx.parameters().to_vec()
            }
            InputId::Vol(id) => {
                if matches!(id, VolSurfaceId::Fx(_)) {
                    kinds_seen.insert("fx vol".to_owned());
                }
                m.state
                    .vols
                    .get_by(|k| k.cmp(id))
                    .expect("stored")
                    .parameters()
                    .to_vec()
            }
        };
        assert!(
            !expected.is_empty(),
            "{:?} contributed nothing, so the fixture does not exercise it",
            span.source
        );
        assert_eq!(
            &lifted.values[span.range()],
            &expected[..],
            "{:?} holds another input's parameters",
            span.source
        );
    }
    // Four curve kinds, plus the seven other sources the fixture holds.
    assert_eq!(
        kinds_seen.len(),
        11,
        "not every input kind was lifted: {kinds_seen:?}"
    );
}

/// Two markets that differ only in a vol surface are two markets.
#[test]
fn a_vol_surface_distinguishes_two_markets() {
    let plain = market();
    let with_vols = market().with_fx_vols(vol_surface());
    assert_ne!(plain, with_vols, "equality ignored the vol surface");
    assert_eq!(plain, market(), "equality is not reflexive over a rebuild");
}

/// [`full_market`] with the stores it leaves empty filled too — every kind
/// the walk can list, so a perturbation of each is possible.
fn every_store_market() -> MarketContext {
    use crate::marketdata::base_correlation::BaseCorrelation;
    use crate::marketdata::credit_vol::CreditVolSurface;
    use crate::marketdata::inflation_vol::{CpiVolSurface, YoyVolSurface};
    use crate::marketdata::rate_vol::VolConvention;
    full_market()
        .with_base_correlation(
            "ITRAXX.MAIN.46v1".parse().unwrap(),
            Arc::new(BaseCorrelation::flat(0.30).expect("in range")),
        )
        .with_swaption_vols(usd(), rate_grid(0.0081))
        .with_bond_yield_vols("USD", rate_grid(0.0072))
        .with_cap_vols(usd(), rate_grid(0.0093))
        .with_credit_vols(
            "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            CreditVolSurface::flat(0.45).expect("in range"),
        )
        .with_yoy_vols(
            "US-CPI",
            YoyVolSurface::flat(0.011, VolConvention::Normal).expect("in range"),
        )
        .with_cpi_vols(
            "US-CPI",
            CpiVolSurface::flat(0.021, VolConvention::Normal).expect("in range"),
        )
        .with_basket_correlation("BASKET-1", 0.30)
        .expect("in range")
        .with_cms_spread_correlation("USD-SOFR-IRS-2Y", "USD-SOFR-IRS-10Y", 0.72)
        .expect("in range")
        .with_recovery_floor("ITRAXX.MAIN.46v1".parse().unwrap(), 0.10)
        .expect("in range")
        .with_copula_dof("ITRAXX.MAIN.46v1".parse().unwrap(), 4.0, 6.0)
        .expect("in range")
}

fn gbp() -> Currency {
    "GBP".parse().expect("a currency")
}

fn rate_grid(vol: f64) -> crate::marketdata::rate_vol::RateVolSurface {
    use crate::marketdata::rate_vol::{RateVolSurface, VolConvention};
    RateVolSurface::new(
        vec![1.0, 5.0],
        vec![1.0, 10.0],
        &[vec![vol, vol], vec![vol, vol]],
        VolConvention::Normal,
    )
    .expect("well formed")
}

/// Adding prints patches the market's visible store at the prints added
/// rather than rebuilding it, and the patch is the rebuild: every entry,
/// in order, equal to what the history reads at the market's date. The
/// added set restates a pinned print, restates a fetched one, adds a new
/// key between existing ones, adds one dated after the market (which
/// stays invisible), and repeats a value. Run on a market whose history
/// another copy shares, and on one that owns it.
#[test]
fn adding_prints_patches_the_store_to_what_a_rebuild_reads() {
    let on = d(2026, 1, 1);
    let pinned = FixingStore::from_observations(&[
        (IDX, d(2025, 12, 1), 0.0310),
        (IDX, d(2025, 12, 3), 0.0312),
        ("USD-FEDFUNDS", d(2025, 12, 1), 0.0301),
        (IDX, d(2025, 12, 31), 0.0315),
    ])
    .expect("prints");
    let base = MarketContext::new(on)
        .with_fixings(pinned)
        .with_fixings_fetched(
            &[
                (IDX.to_owned(), d(2025, 12, 2), 0.0311),
                ("EUR-ESTR".to_owned(), d(2025, 12, 2), 0.0201),
            ],
            d(2025, 12, 20),
        );
    let added = FixingStore::from_observations(&[
        (IDX, d(2025, 12, 1), 0.0399),
        (IDX, d(2025, 12, 2), 0.0388),
        (IDX, d(2025, 12, 4), 0.0313),
        (IDX, d(2026, 1, 2), 0.0377),
        (IDX, d(2025, 12, 31), 0.0315),
        ("EUR-ESTR", d(2025, 12, 1), 0.0200),
    ])
    .expect("prints");
    let shared = base.clone().with_fixings_added(&added);
    let owned = {
        let copy = base.clone();
        drop(base);
        copy.with_fixings_added(&added)
    };
    for market in [&shared, &owned] {
        let rebuilt = market.history.as_known_on(on);
        assert_eq!(market.state.observations.fixings, rebuilt);
        assert_eq!(market.state.observations.fixings.len(), 8);
    }
}

/// A market to value against reads what adding the prints as pins
/// reads — restatements of a pin and of a fetch, new prints, a print
/// repeating its value — and leaves the history as it was.
#[test]
fn valuing_with_prints_reads_what_adding_them_reads() {
    let on = d(2026, 1, 1);
    let base = MarketContext::new(on)
        .with_fixings(
            FixingStore::from_observations(&[
                (IDX, d(2025, 12, 1), 0.0310),
                ("USD-FEDFUNDS", d(2025, 12, 1), 0.0301),
                (IDX, d(2025, 12, 31), 0.0315),
            ])
            .expect("prints"),
        )
        .with_fixings_fetched(&[(IDX.to_owned(), d(2025, 12, 2), 0.0311)], on);
    let today = FixingStore::from_observations(&[
        (IDX, d(2025, 12, 1), 0.0399),
        (IDX, d(2025, 12, 2), 0.0388),
        (IDX, d(2025, 12, 4), 0.0313),
        (IDX, d(2025, 12, 31), 0.0315),
        ("EUR-ESTR", d(2026, 1, 1), 0.0200),
    ])
    .expect("prints");
    let tomorrow =
        FixingStore::from_observations(&[(IDX, d(2026, 1, 2), 0.0377)]).expect("a print");
    for added in [&today, &tomorrow] {
        let valued = base.clone().valuing_with_fixings(added);
        let pinned = base.clone().with_fixings_added(added);
        assert_eq!(
            valued.state.observations.fixings,
            pinned.state.observations.fixings
        );
    }
    let valued = base.clone().valuing_with_fixings(&today);
    assert_eq!(valued.history, base.history, "the history is not copied");
    assert_eq!(valued.state.observations.fixings.len(), 6);
}

fn cid(name: &str) -> crate::statics::credit_identity::CreditCurveId {
    format!("{name}/SeniorUnSec/XR14/USD")
        .parse()
        .expect("a credit identity")
}

/// One perturbation per store the walk yields. Each adds one entry to one
/// store — a change of exactly that store that also moves the layout, so
/// the view's rejection is testable too.
fn one_entry_more_in_each_store() -> Vec<Box<dyn Fn(MarketContext) -> MarketContext>> {
    use crate::marketdata::credit_vol::CreditVolSurface;
    use crate::marketdata::inflation_vol::{CpiVolSurface, YoyVolSurface};
    use crate::marketdata::rate_vol::VolConvention;
    vec![
        Box::new(|m| {
            m.with_discount(
                CollateralSpec::Named("CSA-ACME".to_owned()),
                Arc::new(discount_curve()),
            )
        }),
        Box::new(|m| m.with_projection("USD-SOFR-1M", Arc::new(projection_curve()))),
        Box::new(|m| m.with_repo_curve("ACME-BOND-2", Arc::new(repo_curve()))),
        Box::new(|m| m.with_security_spread("ACME-SEC-2", Arc::new(repo_curve()))),
        // One credit entry without a recovery and one with: `credit` and
        // `recovery` are two listed kinds of the one store.
        Box::new(|m| m.with_credit_curve(cid("BETA"), Arc::new(survival()), None)),
        Box::new(|m| m.with_credit_curve(cid("GAMMA"), Arc::new(survival()), Some(0.35))),
        Box::new(|m| m.with_inflation_curve("UK-RPI", Arc::new(inflation()))),
        Box::new(|m| {
            m.with_fixings(
                FixingStore::from_observations(&[
                    (IDX, d(2025, 12, 1), 0.0310),
                    (IDX, d(2025, 12, 31), 0.0315),
                    // On or before the market's date: a later print is
                    // not yet published there, and the walk does not see it.
                    (IDX, d(2025, 11, 28), 0.0320),
                ])
                .expect("well formed"),
            )
        }),
        Box::new(|m| {
            m.with_fx_rates(
                FxRates::from_quotes(&[
                    (CurrencyPair::new(eur(), usd()), 1.08),
                    (CurrencyPair::new(gbp(), usd()), 1.27),
                ])
                .expect("well formed"),
            )
        }),
        Box::new(|m| {
            m.with_fx_vols(
                FxVolSurface::new(
                    CurrencyPair::new(gbp(), usd()),
                    DeltaConvention::Fwd,
                    r(),
                    vec![(
                        d(2026, 7, 1),
                        FxVolSmile::from_quotes(0.09, 0.01, 0.003).expect("well formed"),
                    )],
                )
                .expect("well formed"),
            )
        }),
        Box::new(|m| m.with_swaption_vols(eur(), rate_grid(0.0061))),
        Box::new(|m| m.with_bond_yield_vols("EUR", rate_grid(0.0052))),
        Box::new(|m| m.with_cap_vols(eur(), rate_grid(0.0073))),
        Box::new(|m| {
            m.with_credit_vols(cid("BETA"), CreditVolSurface::flat(0.40).expect("in range"))
        }),
        Box::new(|m| {
            m.with_yoy_vols(
                "UK-RPI",
                YoyVolSurface::flat(0.012, VolConvention::Normal).expect("in range"),
            )
        }),
        Box::new(|m| {
            m.with_cpi_vols(
                "UK-RPI",
                CpiVolSurface::flat(0.022, VolConvention::Normal).expect("in range"),
            )
        }),
        Box::new(|m| {
            m.with_base_correlation(
                "CDX.IG.46v1".parse().unwrap(),
                Arc::new(
                    crate::marketdata::base_correlation::BaseCorrelation::flat(0.25)
                        .expect("in range"),
                ),
            )
        }),
        Box::new(|m| {
            m.with_basket_correlation("BASKET-2", 0.20)
                .expect("in range")
        }),
        Box::new(|m| {
            m.with_cms_spread_correlation("USD-SOFR-IRS-5Y", "USD-SOFR-IRS-30Y", 0.65)
                .expect("in range")
        }),
        Box::new(|m| {
            m.with_recovery_floor("CDX.IG.46v1".parse().unwrap(), 0.05)
                .expect("in range")
        }),
        Box::new(|m| {
            m.with_copula_dof("CDX.IG.46v1".parse().unwrap(), 5.0, 7.0)
                .expect("in range")
        }),
        Box::new(|m| m.with_pinned_input("recovery:BETA", 0.35)),
    ]
}

/// Two markets that differ only in one walked store are two markets — for
/// **every** store the walk yields, not the one a test happened to pick.
///
/// `basket_correlations` and `cms_spread_correlations` were walked, lifted
/// and listed, and absent from `eq`: two markets differing only in a
/// basket correlation compared equal, and a view lifted from one accepted
/// the other. The vol-surface test above could not see it, because it
/// perturbs one store. This one perturbs each store the listing names and
/// checks that the set it perturbed **is** the set the listing names, so a
/// store the walk gains without a perturbation here fails naming itself.
#[test]
fn every_walked_store_distinguishes_two_markets() {
    use std::collections::BTreeSet;

    let base = every_store_market();
    let listed: BTreeSet<&str> = base.contents().into_iter().map(|(kind, _)| kind).collect();

    let own = base.lift::<f64>();
    let mut exercised = BTreeSet::new();
    for perturb in &one_entry_more_in_each_store() {
        let other = perturb(base.clone());
        let added: BTreeSet<&str> = other
            .contents()
            .into_iter()
            .filter(|row| !base.contents().contains(row))
            .map(|(kind, _)| kind)
            .collect();
        assert!(
            !added.is_empty(),
            "a perturbation added no row, so it changed nothing the listing sees"
        );
        // `assert!` rather than `assert_ne!`: a failure here is a store
        // name, not a diff of two markets' every field.
        assert!(
            base != other,
            "equality ignored a change to {added:?}: the store is walked and not compared"
        );
        assert!(
            other.view(&own).is_err(),
            "a view of a market differing in {added:?} accepted the base's lift"
        );
        exercised.extend(added);
    }

    // The listing is the walk's own report of what it yields; a kind it
    // names that nothing above perturbed is a store this test does not
    // cover, and a kind perturbed that it does not name is a fixture that
    // reaches no store.
    assert_eq!(
        exercised,
        listed,
        "the perturbed stores and the listed kinds differ: listed-only {:?}, perturbed-only {:?}",
        listed.difference(&exercised).collect::<Vec<_>>(),
        exercised.difference(&listed).collect::<Vec<_>>()
    );

    // Not only an added entry: the same key at another value is another
    // market, which is what a hand-written `eq` that skips the field
    // cannot tell.
    assert!(
        base != base
            .clone()
            .with_basket_correlation("BASKET-1", 0.31)
            .expect("in range"),
        "equality ignored a basket correlation's value"
    );
    assert!(
        base != base
            .clone()
            .with_cms_spread_correlation("USD-SOFR-IRS-2Y", "USD-SOFR-IRS-10Y", 0.71)
            .expect("in range"),
        "equality ignored a CMS spread correlation's value"
    );
}

/// A lift from an equal clone is accepted by the original, and prices the
/// same: the layout is compared by value once the pointer check fails.
#[test]
fn a_lift_from_an_equal_clone_is_accepted() {
    let m = full_market();
    let twin = m.clone();
    let lifted_twin = twin.lift::<f64>();
    let own = m.lift::<f64>();
    let via_twin = m.view(&lifted_twin).expect("an equal layout");
    let via_own = m.view(&own).expect("its own layout");
    let trade = AnyInstrument::Vanilla(swap(0.030));
    assert_eq!(
        via_twin.npv(&trade).expect("prices"),
        via_own.npv(&trade).expect("prices")
    );
}

/// A ladder with one entry per pillar, for pinning tests that do not need a
/// solve to have produced it.
fn ladder_for(curve: &Curve) -> CurveProvenance {
    let n = curve.parameter_count();
    let entries = (0..n)
        .map(|i| ProvenanceEntry {
            maturity: d(2027 + i32::try_from(i).expect("a small ladder"), 1, 1),
            quote: 0.03,
            tenor: None,
            label: None,
        })
        .collect();
    // An identity `∂z/∂q`: the shape is what these tests are about, not the
    // numbers. `tests/calibration_jacobian.rs` checks the real ones.
    let jacobian = (0..n)
        .map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect())
        .collect();
    CurveProvenance::from_parts(entries, jacobian).expect("a square ladder")
}

/// What is pinned decides whether a ladder comes with it: the same curve
/// pinned bare carries none, pinned with one carries it. The two builder
/// calls differ only in the argument's type.
#[test]
fn the_pinned_type_decides_whether_a_ladder_comes_with_it() {
    let curve = discount_curve();
    let id = CurveId::Discount(CollateralSpec::Currency(usd()));

    let bare = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve.clone()));
    assert!(bare.provenance(&id).is_none());

    let ladder = Arc::new(ladder_for(&curve));
    let pinned = MarketContext::new(r()).with_discount(
        CollateralSpec::Currency(usd()),
        PinnedCurve::from(Arc::new(curve))
            .with_provenance(Arc::clone(&ladder))
            .expect("a matching ladder"),
    );
    assert_eq!(
        pinned.provenance(&id).expect("a ladder").len(),
        ladder.len()
    );
}

/// One curve serving two roles shares **one** ladder handle rather than two
/// copies — which is what lets both roles' risk meet in the same par column
/// rather than in two disjoint sets.
#[test]
fn one_curve_under_two_roles_shares_one_ladder() {
    let curve = Arc::new(discount_curve());
    let ladder = Arc::new(ladder_for(&curve));
    let m = MarketContext::new(r())
        .with_discount(
            CollateralSpec::Currency(usd()),
            PinnedCurve::from(Arc::clone(&curve))
                .with_provenance(Arc::clone(&ladder))
                .expect("a matching ladder"),
        )
        .with_projection(
            "USD-SOFR",
            PinnedCurve::from(Arc::clone(&curve))
                .with_provenance(Arc::clone(&ladder))
                .expect("a matching ladder"),
        );

    let via_discount = m
        .provenance(&CurveId::Discount(CollateralSpec::Currency(usd())))
        .expect("a ladder");
    let via_projection = m
        .provenance(&CurveId::Projection("USD-SOFR".into()))
        .expect("a ladder");
    // Pointer identity, not value equality: two equal copies would report
    // the same numbers and still be the wrong thing.
    assert!(Arc::ptr_eq(via_discount, via_projection));
}

/// Saved and read back, the two roles still share one ladder and one
/// curve: a save writes each shared handle once and reads it back into one
/// allocation, so the par column the roles meet in survives the trip.
#[cfg(feature = "serde")]
#[test]
fn a_saved_market_still_shares_its_handles() {
    let curve = Arc::new(discount_curve());
    let ladder = Arc::new(ladder_for(&curve));
    let pinned = || {
        PinnedCurve::from(Arc::clone(&curve))
            .with_provenance(Arc::clone(&ladder))
            .expect("a matching ladder")
    };
    let m = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), pinned())
        .with_projection("USD-SOFR", pinned());

    let bytes = crate::persist::to_bytes(&m).expect("a market saves");
    let back: MarketContext = crate::persist::from_bytes(&bytes).expect("and reads back");

    assert_eq!(back, m);
    let discount = CurveId::Discount(CollateralSpec::Currency(usd()));
    let projection = CurveId::Projection("USD-SOFR".into());
    assert!(Arc::ptr_eq(
        back.provenance(&discount).expect("a ladder"),
        back.provenance(&projection).expect("a ladder"),
    ));
    assert_eq!(**back.provenance(&discount).expect("a ladder"), *ladder);
    let curves: Vec<&Arc<Curve>> = back
        .state
        .terms
        .entries
        .iter()
        .filter_map(|(_, term)| term.rate())
        .collect();
    assert!(
        curves.len() == 2 && Arc::ptr_eq(curves[0], curves[1]),
        "the two roles read one curve"
    );
}

#[cfg(feature = "serde")]
#[test]
fn a_saved_historical_snapshot_restores_its_shared_curve_and_ladder() {
    let curve = Arc::new(discount_curve());
    let ladder = Arc::new(ladder_for(&curve));
    let pinned = PinnedCurve::from(curve)
        .with_provenance(Arc::clone(&ladder))
        .expect("a matching ladder");
    let later = r().tomorrow().expect("the next day");
    let market = MarketContext::new(r())
        .with_discount(CollateralSpec::Currency(usd()), pinned.clone())
        .with_projection(IDX, pinned)
        .with_pinned_input("shock", 0.0)
        .on(later)
        .with_pinned_input("shock", 1.0);

    let bytes = crate::persist::to_bytes(&market).expect("save both dates");
    let restored: MarketContext = crate::persist::from_bytes(&bytes).expect("read both dates");
    assert_eq!(restored, market);
    assert_eq!(restored.dates(), [r(), later]);
    assert_eq!(restored.try_pinned_input("shock"), Some(1.0));
    assert!(restored.curves().is_empty());

    let historical = restored.on(r());
    assert_eq!(historical.try_pinned_input("shock"), Some(0.0));
    let curves = historical.curves();
    assert_eq!(curves.len(), 2);
    assert!(Arc::ptr_eq(&curves[0].1, &curves[1].1));
    let first = historical
        .provenance(&curves[0].0)
        .expect("discount ladder");
    let second = historical
        .provenance(&curves[1].0)
        .expect("projection ladder");
    assert!(Arc::ptr_eq(first, second));
    assert_eq!(first, &ladder);
    let saved_again = crate::persist::to_bytes(&historical.on(later)).expect("save again");
    assert_eq!(saved_again, bytes);
}

/// A ladder whose length does not describe its curve is refused before a
/// market exists. The alternative is an out-of-bounds read at flip time, far
/// from the mistake that caused it.
#[test]
fn a_ladder_that_does_not_describe_its_curve_is_refused_at_the_door() {
    let curve = discount_curve();
    assert!(curve.parameter_count() > 1, "the fixture must have room");
    let short = Arc::new(
        CurveProvenance::from_parts(
            vec![ProvenanceEntry {
                maturity: d(2027, 1, 1),
                quote: 0.03,
                tenor: None,
                label: None,
            }],
            vec![vec![1.0]],
        )
        .expect("a square ladder"),
    );
    let err = PinnedCurve::from(Arc::new(curve.clone()))
        .with_provenance(short)
        .expect_err("a one-calibration instrument ladder cannot describe this curve");
    assert_eq!(err.calibration_instruments, 1);
    assert_eq!(err.parameters, curve.parameter_count());
}

/// Provenance is excluded from equality, alongside the derived layout: two
/// markets holding identical curves are the same market whether one was
/// calibrated and the other pinned by hand, and a view lifted from one is
/// accepted by the other.
#[test]
fn a_ladder_does_not_make_two_equal_markets_unequal() {
    let curve = Arc::new(discount_curve());
    let ladder = Arc::new(ladder_for(&curve));
    let hand =
        MarketContext::new(r()).with_discount(CollateralSpec::Currency(usd()), Arc::clone(&curve));
    let calibrated = MarketContext::new(r()).with_discount(
        CollateralSpec::Currency(usd()),
        PinnedCurve::from(Arc::clone(&curve))
            .with_provenance(ladder)
            .expect("a matching ladder"),
    );

    assert_eq!(hand, calibrated);
    let lifted = hand.lift::<f64>();
    assert!(calibrated.view(&lifted).is_ok());
}

/// The lift order of the rate curves is the curve identity's own order,
/// so binding in any order lists the same sequence: every discount curve,
/// then every projection, then every repo, then every spread.
#[test]
fn the_curve_order_is_the_identitys_not_the_binding_order() {
    let r = Date::new(2026, 1, 1).expect("valid date");
    let curve = || {
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                r,
                &[(Date::new(2027, 1, 1).expect("valid date"), 0.97)],
            )
            .expect("curve"),
        ))
    };
    let usd: Currency = "USD".parse().expect("a currency");
    let forward = MarketContext::new(r)
        .with_repo_curve("UST-5Y", curve())
        .with_security_spread("BOND-1", curve())
        .with_projection("USD-SOFR", curve())
        .with_discount(CollateralSpec::Currency(usd), curve());
    let backward = MarketContext::new(r)
        .with_discount(CollateralSpec::Currency(usd), curve())
        .with_projection("USD-SOFR", curve())
        .with_security_spread("BOND-1", curve())
        .with_repo_curve("UST-5Y", curve());
    let order = |m: &MarketContext| m.curves().into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    assert_eq!(order(&forward), order(&backward));
    assert_eq!(
        order(&forward),
        vec![
            CurveId::Discount(CollateralSpec::Currency(usd)),
            CurveId::Projection("USD-SOFR".to_owned()),
            CurveId::Repo("UST-5Y".to_owned()),
            CurveId::SecuritySpread("BOND-1".to_owned()),
        ]
    );
    assert_eq!(forward, backward);
}

#[test]
fn incremental_book_reuses_only_unaffected_positions() {
    use crate::{Book, BookCache, ScenarioPool, Trade};
    let book = Arc::new(Book::of(vec![
        Trade::new("swap", AnyInstrument::Vanilla(swap(0.02)), 2.),
        Trade::new("credit", AnyInstrument::Cds(cds(0.01)), -1.),
        Trade::new("swap", AnyInstrument::Vanilla(swap(0.03)), -1.),
    ]));
    let base = Arc::new(market());
    let cache = Arc::new(BookCache::new(book.clone(), base.clone()).unwrap());
    let projection = Arc::new(market().with_projection(IDX, Arc::new(discount_curve())));
    let shared = Arc::new(market().with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(projection_curve()),
    ));
    let unused = Arc::new(market().with_repo_curve("ACME-BOND", Arc::new(discount_curve())));
    let markets = [projection, base, shared, unused];
    assert!(ScenarioPool::new(0).is_err());
    let pool = ScenarioPool::new(2).unwrap();
    assert!(pool.prices(&cache, &[]).unwrap().is_empty());
    let missing = Arc::new(MarketContext::new(r()));
    assert!(pool.prices(&cache, &[missing]).is_err());
    for _ in 0..2 {
        let rows = pool.prices(&cache, &markets).unwrap();
        for ((m, count), row) in markets.iter().zip([2, 0, 3, 0]).zip(rows) {
            assert_eq!(row, (book.npv_on(m).unwrap(), count));
            let (pv, risk, n) = cache.risk_on(m).unwrap();
            assert_eq!(n, count);
            let (full, expected) = book.risk_on(m).unwrap();
            assert!((pv - full).abs() < 1e-7);
            for e in risk.entries().iter().chain(expected.entries()) {
                let actual = risk.get(&e.id).unwrap_or_default();
                let wanted = expected.get(&e.id).unwrap_or_default();
                assert!((actual - wanted).abs() < 1e-7 + 1e-12 * wanted.abs());
            }
        }
    }
}

#[test]
fn incremental_risk_groups_cross_blocks_and_refresh_for_new_levels() {
    use crate::{Book, BookCache, ScenarioPool, Trade};
    let mut trades = vec![Trade::new("rate", AnyInstrument::Vanilla(swap(0.03)), 1.); 300];
    trades.push(Trade::new("credit", AnyInstrument::Cds(cds(0.01)), -1.));
    let book = Arc::new(Book::of(trades));
    let cache = Arc::new(BookCache::new(book.clone(), Arc::new(market())).unwrap());
    let pool = ScenarioPool::new(1).unwrap();
    for step in 1..=20 {
        let rate = 0.02 + f64::from(step) * 0.001;
        let curve = Curve::flat(r(), rate, DayCountFraction::Act365Fixed).unwrap();
        let shock = Arc::new(market().with_projection(IDX, Arc::new(curve)));
        let (full, expected) = book.risk_on(&shock).unwrap();
        let (pv, actual, count) = cache.risk_on(&shock).unwrap();
        assert_eq!(count, 300);
        assert!((pv - full).abs() < 1e-6);
        assert_eq!(pool.prices(&cache, &[shock]).unwrap(), vec![(full, count)]);
        for e in expected.entries().iter().chain(actual.entries()) {
            let a = actual.get(&e.id).unwrap_or_default();
            let b = expected.get(&e.id).unwrap_or_default();
            assert!((a - b).abs() < 1e-6 + 1e-12 * b.abs());
        }
    }
    let (_, risk, count) = cache.risk_on(&market()).unwrap();
    assert_eq!(count, 0);
    let (_, expected) = book.risk_on(&market()).unwrap();
    for e in expected.entries() {
        assert!(
            (risk.get(&e.id).unwrap_or_default() - e.value).abs() < 1e-6 + 1e-12 * e.value.abs()
        );
    }
}

/// Every product on its fixture market with one input taken away either
/// prices without it or says which input is missing, by the row that puts it
/// back: never that the product is unsupported.
#[test]
fn a_missing_input_is_named_whatever_the_product() {
    use crate::market::product_differential as fixture;
    use crate::{Book, Trade};
    let full = fixture::market();
    let price = |market: &MarketContext, product: &AnyInstrument| {
        let lifted = market.lift::<f64>();
        let view = market.view(&lifted).expect("layout");
        Book::new()
            .with(Trade::new("T", product.clone(), 1.0))
            .npv_with(&view)
    };
    // The full market less one thing each, by what is gone.
    let mut lacking: Vec<(String, MarketContext)> = Vec::new();
    for (at, (id, _)) in full.state.terms.entries.iter().enumerate() {
        let mut less = full.clone();
        less.layout.take();
        less.state.terms.entries.remove(at);
        lacking.push((id.to_string(), less));
        if matches!(id, CurveId::Credit(_)) {
            let mut less = full.clone();
            less.layout.take();
            if let Term::Survival(entry) = &mut less.state.terms.entries[at].1 {
                entry.recovery = None;
            }
            lacking.push((format!("recovery of {id}"), less));
        }
    }
    for id in full.state.vols.keys() {
        let mut less = full.clone();
        less.layout.take();
        less.state.vols.retain(|held, _| held != id);
        lacking.push((id.to_string(), less));
    }
    for id in full.state.marks.keys() {
        let mut less = full.clone();
        less.layout.take();
        less.state.marks.retain(|held, _| held != id);
        lacking.push((id.to_string(), less));
    }
    lacking.push(("fx".to_owned(), full.clone().with_fx_rates(FxRates::new())));
    let (mut unnamed, mut named) = (Vec::new(), 0);
    for (name, product, _) in fixture::families() {
        if price(&full, &product).is_err() {
            unnamed.push(format!("{name}: does not price on its own market"));
        }
        for (gone, market) in &lacking {
            // A product with no cashflow table refuses for that, whatever the
            // market holds.
            let tabled = product.cashflow_records(&full).is_ok();
            let table = || product.cashflow_records(market).map(|_| 0.0);
            let refused = [
                price(market, &product).err(),
                tabled.then(table).and_then(Result::err),
            ];
            for error in refused.into_iter().flatten() {
                if error.missing_input().is_some() {
                    named += 1;
                } else {
                    unnamed.push(format!("{name} without {gone}: {error}"));
                }
            }
        }
    }
    assert!(named > 100, "only {named} refusals were seen");
    assert!(unnamed.is_empty(), "{}", unnamed.join("\n"));
}
