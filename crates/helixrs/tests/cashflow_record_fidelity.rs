//! The cashflow table and the valuation describe one trade.
//!
//! A bare `AnyInstrument::legs()` list omits product-specific projection
//! curves, payment timing, past payments and cashflows outside coupon legs.
//! The exhaustive product match checks each contract against its valuation.
//!
//! # Counterexamples to valuing bare legs
//!
//! The EUR fixture uses 2026-01-02 as the valuation date, flat 3% discounting
//! and independent EURIBOR-3M and EURIBOR-6M projection curves. The table
//! compares the sum obtained under a single projection and coupon-only
//! assumptions with each product's NPV.
//!
//! | product | pv column sums to | npv | gap |
//! |---|---|---|---|
//! | vanilla | 19,213.5353008966 | 19,213.5353008966 | 0 |
//! | zero-coupon swap | 181,123.0643747596 | 3,372.4349789244 | 177,750.63 |
//! | tenor basis | 6,937.4907389726 | 27,875.9803388945 | −20,938.49 |
//! | floating-rate note | 106,871.0624303166 | 967,225.3959199581 | −860,354.33 |
//!
//! **Compounding.** With the 3M curve flat at zero the fixed rows sum to
//! **100,000.0000000000** — `N·K·τ` at τ exactly 5.0 on 30/360 — while the leg
//! accrues `N·((1+K)^τ − 1)` = 104,080.80 and the swap is worth
//! **−89,546.3700662026** against the table's **+86,035.4333489642**.
//!
//! **Projection.** The 6M leg reads **0.026311011** and the 3M leg
//! **0.024734538**, and every rate is identical whether the 3M curve is flat at
//! 2.05% or at 1.00% — while a market lacking the key refuses with
//! `MissingCurve { key: "projection(EUR-EURIBOR-3M)" }`.
//!
//! **The seasoned trade.** A swap effective 2024-01-08 valued at 2026-01-02
//! raises "cannot discount to 2025-01-08: it precedes the curve's reference
//! date 2026-01-02" instead of reporting a table.
//!
//! **The note with separate face repayment.** Riskless NPV
//! **9.67225395919958130e5**, risky **9.28489189445965458e5**, discount margin
//! at 99.5 clean **−5.96461640670896236e-3**, 20 coupons in the leg against 21
//! projected flows — the twenty-first being the face, appended beside the leg.

use crate::common::{d, eur, usd, valuation};
use std::sync::Arc;

use jiff::civil::Date;

use crate::common::Projections;
use helixrs::curves::survival::IsdaSurvival;

use helixrs::statics::conventions::DayType;
use helixrs::statics::indices::registry as index_registry;
use helixrs::statics::securities::ExDivRule;
use helixrs::statics::templates::registry;

/// The market's key for a credit named in a test: a spelling that already
/// is an identity is kept; a bare entity is the standard North American
/// contract's tier and clause in USD; a bare index is its first version.
fn cid(name: &str) -> helixrs::CreditCurveId {
    if let Ok(id) = name.parse::<helixrs::CreditCurveId>() {
        return id;
    }
    let spelled = if name.contains('.') {
        format!("{name}v1")
    } else {
        format!("{name}/SeniorUnSec/XR14/EUR")
    };
    spelled.parse().expect("a credit identity")
}
use helixrs::{
    AnyIndex, AnyInstrument, AnyTemplate, Callability, CallableBond, CollateralSpec, Column, Curve,
    DayCountFraction, Direction, FixedRateBond, FixingStore, FloatingRateNote, Frequency, Leg,
    MarketContext, Period, PeriodUnit, PiecewiseDiscount, Priceable, PricingRiskFactors,
    PricingView, Records, Survival, TenorBasisSwap, YieldCurve, ZeroCouponSwap, cashflow_records,
    leg_cashflow_records, swap_builder_on_index,
};

const NOTIONAL: f64 = 1_000_000.0;
const EUR3M: &str = "EUR-EURIBOR-3M";
const EUR6M: &str = "EUR-EURIBOR-6M";
const ISSUER: &str = "ACME";
const ESTR: &str = "EUR-ESTR";
const USD3M: &str = "USD-SOFR-TERM-3M";

/// A flat continuously-compounded curve anchored at `asof`, long enough to span
/// every trade here.
fn flat_from(asof: Date, rate: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [1i64, 30, 91, 182, 365, 730, 1095, 1460, 1825, 2555, 3650]
        .iter()
        .map(|days| {
            let date = asof + jiff::Span::new().days(*days);
            let t = f64::from(i32::try_from(*days).expect("small")) / 365.0;
            (date, (-rate * t).exp())
        })
        .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(asof, &pillars).expect("well ordered"),
    )
}

fn flat(rate: f64) -> Curve {
    flat_from(valuation(), rate)
}

/// A EUR market discounting at 3%, with the two EURIBOR projection curves set
/// independently so a leg reading the wrong one is visible.
fn eur_market(three_month: f64, six_month: f64) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(flat(0.03)))
        .with_projection(EUR3M, Arc::new(flat(three_month)))
        .with_projection(EUR6M, Arc::new(flat(six_month)))
        .with_projection(ESTR, Arc::new(flat(0.0290)))
        .with_fixings(published())
}

/// The prints a coupon resetting on or before the valuation date reads. The
/// note's first period resets two business days before it accrues, which lands
/// on the valuation date itself.
fn published() -> FixingStore {
    FixingStore::from_observations(&[
        (EUR3M, d(2026, 1, 2), 0.0205),
        (EUR6M, d(2026, 1, 2), 0.0250),
        (ESTR, d(2026, 1, 6), 0.0290),
    ])
    .expect("three observations")
}

/// The EUR market with a second currency's discount and projection curves, so
/// a cross-currency swap resolves and is refused for its declaration rather
/// than for a missing input.
fn xccy_market() -> MarketContext {
    eur_market(0.0205, 0.0250)
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.04)))
        .with_projection(USD3M, Arc::new(flat(0.042)))
}

/// The EUR market with a credit entity, so a credit product resolves and is
/// refused for its declaration rather than for a missing curve.
fn credit_market() -> MarketContext {
    let survival = Arc::new(Survival::Isda(
        IsdaSurvival::new(
            valuation(),
            &[(d(2029, 1, 1), 0.0120), (d(2036, 1, 1), 0.0190)],
            DayCountFraction::Act365Fixed,
        )
        .expect("well formed"),
    ));
    eur_market(0.0205, 0.0250).with_credit_curve(cid(ISSUER), survival, Some(0.40))
}

fn zcs_swap(fixed_rate: f64) -> ZeroCouponSwap {
    let AnyTemplate::Zcs(t) = registry::lookup("EUR-EURIBOR-3M-ZCS").expect("registered") else {
        panic!("a ZCS template")
    };
    ZeroCouponSwap::from_template(
        &t,
        valuation(),
        Period::new(5, PeriodUnit::Year),
        NOTIONAL,
        fixed_rate,
    )
}

fn zcs(fixed_rate: f64) -> AnyInstrument {
    AnyInstrument::Zcs(Box::new(zcs_swap(fixed_rate)))
}

fn vanilla() -> AnyInstrument {
    swap_builder_on_index(d(2026, 1, 6), d(2031, 1, 6), EUR3M)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.025)
        .build()
        .expect("well specified")
}

fn ois() -> AnyInstrument {
    swap_builder_on_index(d(2026, 1, 6), d(2031, 1, 6), ESTR)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.024)
        .build()
        .expect("well specified")
}

/// A five-year USD leg paid against a EUR leg received — two currencies on two
/// discount curves, which is what rules a table out.
fn cross_currency() -> helixrs::CrossCurrencySwap {
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, ibor_leg};
    let schedule = helixrs::Schedule::builder(
        d(2026, 1, 6),
        d(2031, 1, 6),
        Period::new(1, PeriodUnit::Year),
        helixrs::statics::calendars::center("EUTA").as_ref(),
    )
    .with_business_day_convention(helixrs::BusinessDayConvention::ModifiedFollowing)
    .with_roll_convention(helixrs::RollConvention::Unadjusted)
    .with_stub(helixrs::StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule");
    let terms = |currency, direction| LegTerms {
        notional: NOTIONAL,
        day_count: DayCountFraction::Act360,
        currency,
        direction,
        payment: PaymentRule::none(),
    };
    let pay = helixrs::CrossCurrencyLeg::new(
        ibor_leg(&schedule, &terms(usd(), Direction::Pay), USD3M, 1.0, 0.0),
        usd(),
        CollateralSpec::Currency(usd()),
        Some(USD3M.to_owned()),
        NOTIONAL,
        0.0,
    );
    let recv = helixrs::CrossCurrencyLeg::new(
        ibor_leg(
            &schedule,
            &terms(eur(), Direction::Receive),
            EUR3M,
            1.0,
            0.0,
        ),
        eur(),
        CollateralSpec::Currency(eur()),
        Some(EUR3M.to_owned()),
        NOTIONAL,
        0.0010,
    );
    helixrs::CrossCurrencySwap::new(pay, recv, 1.08)
}

fn cds() -> helixrs::CreditDefaultSwap {
    helixrs::CreditDefaultSwap::standard(
        &helixrs::statics::templates::credit::cds_standard(),
        valuation(),
        ISSUER,
        eur(),
        5,
        NOTIONAL,
    )
    .with_coupon(0.01)
    .build()
    .expect("a standard contract")
}

/// The refusal a product whose declaration rules a table out must raise.
fn expect_refusal(instrument: &AnyInstrument, m: &MarketContext, product: &str) {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    match helixrs::instrument_cashflow_records(instrument, &resolved) {
        Err(helixrs::PricingError::UnsupportedForProduct {
            entry_point,
            product: named,
        }) => {
            assert_eq!(entry_point, "cashflow_records", "the entry point is named");
            assert_eq!(named, product, "and so is the product");
        }
        other => panic!("{product} must refuse a table, got {other:?}"),
    }
}

/// The 6M leg carries the spread against the 3M leg — the template's own order,
/// so `spread_index` is `EUR-EURIBOR-6M` and `base_index` is `EUR-EURIBOR-3M`.
fn tenor_basis(spread: f64) -> AnyInstrument {
    let AnyTemplate::TenorBasis(t) =
        registry::lookup("EUR-EURIBOR-6M-3M-BASIS").expect("registered")
    else {
        panic!("a basis template")
    };
    AnyInstrument::TenorBasis(Box::new(
        TenorBasisSwap::from_template(&t, d(2026, 1, 6), d(2031, 1, 6), NOTIONAL, spread)
            .expect("a basis swap"),
    ))
}

fn frn() -> FloatingRateNote {
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(EUR3M) else {
        panic!("a registered term index")
    };
    FloatingRateNote::new(&index, d(2026, 1, 6), d(2031, 1, 6), 0.0025, NOTIONAL)
        .expect("a well-formed note")
}

/// A seasoned EUR bullet: 3% annual on 30/360, two coupons already paid.
fn bullet() -> FixedRateBond {
    FixedRateBond::bullet(
        eur(),
        d(2024, 1, 6),
        d(2030, 1, 6),
        0.03,
        Frequency::Annual,
        DayCountFraction::Thirty360,
        NOTIONAL,
    )
    .expect("well formed")
}

fn bond(bond: FixedRateBond) -> AnyInstrument {
    AnyInstrument::Callable(Box::new(CallableBond::new(bond, Vec::new())))
}

fn numbers<'a>(records: &'a Records, name: &str) -> &'a [f64] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Number(v))) => v,
        _ => panic!("{name} is not a number column"),
    }
}
fn dates<'a>(records: &'a Records, name: &str) -> &'a [Option<Date>] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Date(v))) => v,
        _ => panic!("{name} is not a date column"),
    }
}
fn text<'a>(records: &'a Records, name: &str) -> &'a [String] {
    match records.iter().find(|(n, _)| *n == name) {
        Some((_, Column::Text(v))) => v,
        _ => panic!("{name} is not a text column"),
    }
}

/// The records for `instrument`, resolved through the ordinary market seam —
/// the same path the Python binding walks.
fn records_of(
    instrument: &AnyInstrument,
    m: &MarketContext,
) -> Result<Records, Box<dyn std::error::Error>> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted)?;
    let resolved = view.resolve(&instrument.risk_factors()?)?;
    let legs = instrument.legs().ok_or("no legs")?;
    let factors = instrument.risk_factors()?;
    let mut projections = Projections::none();
    if let (Some(key), Some(curve)) = (factors.projection, resolved.fwd.as_ref()) {
        projections = projections.and(key, curve as &dyn YieldCurve<f64>);
    }
    if let (Some(key), Some(curve)) = (factors.second_projection, resolved.second_fwd.as_ref()) {
        projections = projections.and(key, curve as &dyn YieldCurve<f64>);
    }
    Ok(cashflow_records(
        &legs,
        &resolved.disc,
        &projections,
        &resolved.fixings,
        resolved.as_of,
    )?)
}

/// The `pv` column's total, skipping the empty cells — a row that pays nothing
/// carries `NaN`, which is how this table spells "no value" and what a
/// dataframe reads as null. Summing the nulls in would give `NaN` for a
/// perfectly reconciled table.
fn pv_sum(records: &Records) -> f64 {
    numbers(records, "pv").iter().filter(|v| !v.is_nan()).sum()
}

/// A store publishing `rate` at every reset an instrument has already had, so a
/// seasoned trade can be valued at all. Built from the instrument's own coupons
/// rather than from hand-written dates, which would drift with the calendar.
fn fixings_for(instrument: &AnyInstrument, as_of: Date, rate: f64) -> FixingStore {
    let mut observations: Vec<(String, Date, f64)> = Vec::new();
    for leg in instrument.legs().expect("legs") {
        for coupon in leg.coupons() {
            if let (Some(index), Some(reset)) = (coupon.index(), coupon.fixing_date())
                && reset <= as_of
            {
                observations.push((index.to_owned(), reset, rate));
            }
        }
    }
    let borrowed: Vec<(&str, Date, f64)> = observations
        .iter()
        .map(|(i, d, r)| (i.as_str(), *d, *r))
        .collect();
    FixingStore::from_observations(&borrowed).expect("well formed")
}

fn npv_of(instrument: &AnyInstrument, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    Priceable::npv(instrument, &resolved).expect("prices")
}

// --- what each product's table can be ------------------------------------------

/// What a cashflow table is expected to do for a product.
///
/// The match below covers every product and **fails** on one it does not
/// recognise: `AnyInstrument` is an open set, so the compiler does not enforce
/// it and this test does. Every defect this file guards was
/// invisible on a vanilla swap, and a silent wildcard would have let the next
/// one in.
///
/// # The refusal set, audited and frozen
///
/// Twenty-four products report no leg, and the question the freeze had to
/// settle is whether each refuses **by design** or **by omission** — because an
/// omission frozen into a 1.0 contract is a defect with a version number on it.
/// Checked structurally rather than by reading the comments:
///
/// * **Single settlement** — `Fra`, `RateFuture`, `Deposit`, `ZeroCouponBond`,
///   `FxForward`, `FxSwap`, `FxOption`, `BondForward`, `BondFuturePosition`,
///   `CurvePin`. One payment, so there is no strip to tabulate. By design.
///   The FRA still tables that one payment as a `Settlement` row, off its
///   own valuation rather than a leg, the zero-coupon inflation swap its
///   two payments at maturity, `Fixed` and `Indexed`, and the bond forward
///   its `ForwardPayoff` at settlement. The bond total return swap, though it
///   embeds its bond, tables its return and funding flows the same way.
/// * **Embeds a product whose legs are not its own** — `EuropeanSwaption`,
///   `BermudanSwaption`, `BondOption`, `BondTotalReturnSwap`, `AssetSwap`,
///   `RepackNote`. The underlying's coupons are not what the wrapper pays. By
///   design.
/// * **Values a ratio or a survival curve rather than holding coupons** —
///   `InflationLinkedBond`, `PaymentInKindBond`, `IndexCds`,
///   `CreditLinkedNote`, `CdoTranche`, `NthToDefault`. **None of these holds a
///   `Leg` field at all**, so the refusal is structural rather than a hand-out
///   somebody forgot. By design.
/// * **Holds a `Leg` and still refuses** — `InterestRateCapFloor`, and it is
///   the only one. Its `leg` is *the index's own coupons*, the ones the caplets
///   are struck on, and what the strip pays is `max(rate − strike, 0)` per
///   caplet, which is not that leg. Handing it out would hand back the
///   floater's schedule under the cap's name. By design, and the `pub leg`
///   beside it is exactly why this needed checking rather than assuming.
///
/// **No entry refuses by omission**, so the set is frozen as it stands.
#[derive(Debug, PartialEq)]
enum Expectation {
    /// The `pv` column sums to the instrument's `npv`.
    Reconciles,
    /// The product's own declared risk factors rule a table out.
    Refuses,
    /// The product carries no leg, so there is nothing to tabulate.
    NoLegs,
}

#[allow(
    clippy::match_same_arms,
    reason = "each arm carries the reason that product refuses a table, and the \
              reasons differ even where the verdict does not"
)]
fn expectation(instrument: &AnyInstrument) -> Expectation {
    match instrument {
        // Legs in one currency, unweighted, and the whole of the value.
        AnyInstrument::Vanilla(_)
        | AnyInstrument::Ois(_)
        | AnyInstrument::Zcs(_)
        | AnyInstrument::TenorBasis(_)
        | AnyInstrument::MoneyMarket(_) => Expectation::Reconciles,

        // A note reconciles unless it is tagged to an issuer, in which case its
        // flows are survival-weighted and it refuses like any other credit
        // product — from its declaration, not from this arm.
        AnyInstrument::FloatingRateNote(n) => {
            if n.issuer.is_some() || n.cap.is_some() || n.floor.is_some() {
                Expectation::Refuses
            } else {
                Expectation::Reconciles
            }
        }

        // Two currencies on two discount curves. A non-deliverable one pays
        // every row in its settlement currency; a deliverable one tables each
        // leg on its own curves, its value converted into the swap's, and a
        // resetting leg on its reset notionals with the exchanges between them.
        AnyInstrument::CrossCurrency(_) => Expectation::Reconciles,
        // Its premium and protection rows carry their survival weighting in
        // `pv`, beside the accrual on default and the settlements.
        AnyInstrument::Cds(_) => Expectation::Reconciles,

        // The bullet's schedule is its leg; a call schedule, an ex-dividend
        // rule or a credit tag makes the bond worth other than that leg.
        AnyInstrument::Callable(c) => {
            if !c.schedule.is_empty() || c.bond.ex_div.is_some() || c.issuer.is_some() {
                Expectation::Refuses
            } else {
                Expectation::Reconciles
            }
        }

        // No leg of their own — the rest embed a product whose legs are not
        // theirs or pay one settlement.
        AnyInstrument::InflationLinkedBond(_)
        | AnyInstrument::ZeroCouponInflationSwap(_)
        | AnyInstrument::YoyInflationSwap(_)
        | AnyInstrument::PaymentInKindBond(_)
        | AnyInstrument::AssetSwap(_)
        | AnyInstrument::Fra(_)
        | AnyInstrument::RateFuture(_)
        | AnyInstrument::ZeroCouponBond(_)
        | AnyInstrument::FxForward(_)
        | AnyInstrument::CurvePin(_)
        | AnyInstrument::FxSwap(_)
        | AnyInstrument::FxOption(_)
        | AnyInstrument::BondForward(_)
        | AnyInstrument::BondFuturePosition(_)
        | AnyInstrument::BondTotalReturnSwap(_)
        | AnyInstrument::IndexCds(_)
        | AnyInstrument::CreditLinkedNote(_)
        | AnyInstrument::CdoTranche(_)
        | AnyInstrument::NthToDefault(_)
        | AnyInstrument::EuropeanSwaption(_)
        | AnyInstrument::InterestRateCapFloor(_)
        | AnyInstrument::BermudanSwaption(_)
        | AnyInstrument::BondOption(_)
        | AnyInstrument::RepackNote(_)
        | AnyInstrument::CallableSwap(_)
        | AnyInstrument::EquityTotalReturnSwap(_)
        | AnyInstrument::EquityOption(_)
        | AnyInstrument::Fee(_)
        | AnyInstrument::Straddle(_) => Expectation::NoLegs,

        // `AnyInstrument` is an open set, so the compiler does not make this
        // match cover every product. A test is where that obligation belongs: this arm **fails**, so a product added without
        // a recorded expectation breaks the suite rather than being classified
        // by accident. The declaration below is what the freeze promises, and
        // a promise nobody checks is not one.
        other => panic!(
            "{other:?} has no recorded cashflow-table expectation. A product \
             added to `AnyInstrument` must be classified here — reconciling, \
             refusing, or leg-free — and the reason recorded beside it."
        ),
    }
}

// --- the guard ----------------------------------------------------------------

/// Every leg-bearing product's table sums to its own valuation, each with its
/// own arm.
///
/// Not one vanilla USD SOFR swap — one curve, per-coupon legs,
/// forward-starting, no redemption — which is the only shape on which none of
/// the four defects can appear.
#[test]
fn every_leg_bearing_product_reconciles() {
    let m = eur_market(0.0205, 0.0250);

    let mut checked = 0;
    let mut check = |name: &str, instrument: &AnyInstrument| {
        assert_eq!(
            expectation(instrument),
            Expectation::Reconciles,
            "{name} is not classified as reconciling"
        );
        let npv = npv_of(instrument, &m);
        let records =
            records_of(instrument, &m).unwrap_or_else(|e| panic!("{name} produced no table: {e}"));
        let total = pv_sum(&records);
        assert!(
            (total - npv).abs() <= 1e-8 * npv.abs().max(1.0),
            "{name}: the rows sum to {total}, the instrument is worth {npv}"
        );
        checked += 1;
    };

    check("vanilla swap", &vanilla());
    check("overnight indexed swap", &ois());
    check("zero-coupon swap", &zcs(0.02));
    check("tenor basis swap", &tenor_basis(0.0015));
    check(
        "floating-rate note",
        &AnyInstrument::FloatingRateNote(Box::new(frn())),
    );
    check("fixed-rate bullet bond", &bond(bullet()));
    check(
        "amortising bond",
        &bond(
            bullet()
                .with_amortisation(vec![1.0, 1.0, 0.75, 0.75, 0.5, 0.25])
                .expect("a falling profile"),
        ),
    );

    assert_eq!(checked, 7, "every reconciling product has its own arm");

    // The bullet's rows are its coupons still owed and one redemption at
    // maturity; the amortiser's principal steps down where the profile does.
    let table = records_of(&bond(bullet()), &m).expect("a table");
    let kinds = text(&table, "kind");
    assert_eq!(kinds.iter().filter(|k| *k == "Redemption").count(), 1);
    assert_eq!(kinds.len(), 6, "five coupons still owed, and the face");
    let table = records_of(
        &bond(
            bullet()
                .with_amortisation(vec![1.0, 1.0, 0.75, 0.75, 0.5, 0.25])
                .expect("a falling profile"),
        ),
        &m,
    )
    .expect("a table");
    assert_eq!(
        text(&table, "kind")
            .iter()
            .filter(|k| *k == "Redemption")
            .count(),
        4,
        "principal pays down at four period ends still to come, the last at maturity"
    );
}

/// A non-deliverable cross-currency swap seasoned past an FX fixing it has not
/// yet paid: its CLP coupon converts at the print, its USD leg compounds past
/// SOFR prints, and every row — both legs, each on its own side, the final
/// exchanges included — is in USD and sums to the value.
#[test]
fn a_seasoned_non_deliverable_cross_currency_swap_reconciles() {
    let Some(AnyTemplate::Xccy(t)) = registry::lookup("CLP-USD-NDCCS") else {
        panic!("a cross-currency row")
    };
    let swap = helixrs::CrossCurrencySwap::from_template(
        &t,
        d(2025, 7, 3),
        d(2028, 7, 3),
        9.5e9,
        1.0 / 950.0,
        0.06,
    )
    .expect("builds");
    let instrument = AnyInstrument::CrossCurrency(Box::new(swap));
    assert_eq!(expectation(&instrument), Expectation::Reconciles);
    let needed = instrument.fixings_needed(valuation());
    assert!(
        needed
            .iter()
            .any(|(index, date)| index == "FX-USDCLP" && *date < valuation()),
        "seasoned past an FX fixing: {needed:?}"
    );
    let prints: Vec<(&str, Date, f64)> = needed
        .iter()
        .map(|(index, date)| {
            let value = if index == "FX-USDCLP" { 975.0 } else { 0.043 };
            (index.as_str(), *date, value)
        })
        .collect();
    let clp: helixrs::Currency = "CLP".parse().expect("a currency");
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.04)))
        .with_discount(CollateralSpec::under_csa(clp, usd()), Arc::new(flat(0.061)))
        .with_projection("USD-SOFR", Arc::new(flat(0.042)))
        .with_fx_rates(
            helixrs::FxRates::from_quotes(&[(helixrs::CurrencyPair::new(usd(), clp), 950.0)])
                .expect("a quote"),
        )
        .with_fixings(FixingStore::from_observations(&prints).expect("prints"));
    let npv = npv_of(&instrument, &m);
    // The instrument producer: the bare-leg one has no conversions to apply.
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    let records = helixrs::instrument_cashflow_records(&instrument, &resolved).expect("a table");
    let total = pv_sum(&records);
    assert!(
        (total - npv).abs() <= 1e-8 * npv.abs().max(1.0),
        "the rows sum to {total}, the swap is worth {npv}"
    );
    assert!(
        text(&records, "settlement_currency")
            .iter()
            .zip(text(&records, "currency"))
            .all(|(settles, pays)| settles == "USD" || pays == "USD")
    );
    assert_eq!(
        text(&records, "kind")
            .iter()
            .filter(|k| *k == "Redemption")
            .count(),
        2,
        "each leg's final exchange, and no initial one"
    );
}

/// The two shapes a table cannot describe refuse by name, rather than returning
/// a plausible wrong one. They are asserted here, not absent from the check.
#[test]
fn the_products_a_table_cannot_describe_refuse_by_name() {
    // A deliverable cross-currency swap tables each leg and reconciles, a
    // resetting one on its reset notionals.
    let m = xccy_market();
    // As a built swap holds it: both legs compiled receive-oriented, the
    // value subtracting the one it pays.
    let mut built = cross_currency();
    built.pay.coupons = built.pay.coupons.clone().flipped();
    let plain = AnyInstrument::CrossCurrency(Box::new(built));
    assert_eq!(expectation(&plain), Expectation::Reconciles);
    let m = m.with_fx_rates(
        helixrs::FxRates::from_quotes(&[(helixrs::CurrencyPair::new(eur(), usd()), 1.08)])
            .expect("a quote"),
    );
    let mut resetting = cross_currency().with_mtm_resetting(Direction::Receive);
    resetting.pay.coupons = resetting.pay.coupons.clone().flipped();
    let resetting = AnyInstrument::CrossCurrency(Box::new(resetting));
    for swap in [&plain, &resetting] {
        let npv = npv_of(swap, &m);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        let total = pv_sum(
            &helixrs::instrument_cashflow_records(swap, &resolved)
                .expect("a deliverable swap tables"),
        );
        assert!(
            (total - npv).abs() <= 1e-8 * npv.abs().max(1.0),
            "{total} against {npv}"
        );
    }

    // Both CDS legs appear in the table and reconcile.
    let m = credit_market();
    let cds = AnyInstrument::Cds(cds());
    assert_eq!(expectation(&cds), Expectation::Reconciles);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&cds.risk_factors().expect("declares"))
        .expect("resolves");
    let table = helixrs::instrument_cashflow_records(&cds, &resolved).expect("a CDS tables");
    let pv: f64 = match table.column("pv") {
        Some(helixrs::market::frame::Column::Number(values)) => values.iter().sum(),
        _ => panic!("a table has a pv column"),
    };
    let npv = npv_of(&cds, &m);
    assert!(
        (pv - npv).abs() <= 1e-10 * npv.abs().max(1.0),
        "{pv} against {npv}"
    );

    // Three bonds worth other than their schedule, each named.
    let m = eur_market(0.0205, 0.0250)
        .with_pinned_input(helixrs::hull_white_mean_reversion_label(eur()), 0.03)
        .with_pinned_input(helixrs::hull_white_sigma_label(eur()), 0.01);
    let called = AnyInstrument::Callable(Box::new(CallableBond::new(
        bullet(),
        vec![Callability::call(d(2028, 1, 6), 100.0)],
    )));
    assert_eq!(expectation(&called), Expectation::Refuses);
    expect_refusal(&called, &m, "CallableBond");

    let ex_div = bond(bullet().with_ex_div(ExDivRule {
        days: 7,
        day_type: DayType::Business,
    }));
    assert_eq!(expectation(&ex_div), Expectation::Refuses);
    expect_refusal(&ex_div, &m, "CallableBond");

    let m = credit_market();
    let tagged = AnyInstrument::Callable(Box::new(
        CallableBond::new(bullet(), Vec::new()).issued_by(cid(ISSUER)),
    ));
    assert_eq!(expectation(&tagged), Expectation::Refuses);
    expect_refusal(&tagged, &m, "CallableBond");
}

/// The refusal follows from the **declaration** and from nothing else: the same
/// note, tagged and untagged, is refused and served.
#[test]
fn a_tagged_note_refuses_and_the_same_note_untagged_does_not() {
    let m = credit_market();

    let untagged = AnyInstrument::FloatingRateNote(Box::new(frn()));
    assert!(
        records_of(&untagged, &m).is_ok(),
        "an untagged note has a table"
    );

    let tagged = AnyInstrument::FloatingRateNote(Box::new(frn().issued_by(cid(ISSUER))));
    assert_eq!(expectation(&tagged), Expectation::Refuses);
    expect_refusal(&tagged, &m, "FloatingRateNote");

    // A capped note pays less than its rows say.
    let m = eur_market(0.0205, 0.0250).with_cap_vols(
        eur(),
        helixrs::RateVolSurface::new(
            vec![1.0],
            vec![0.25],
            &[vec![0.008]],
            helixrs::VolConvention::Normal,
        )
        .expect("well formed"),
    );
    let capped = AnyInstrument::FloatingRateNote(Box::new(frn().with_cap(0.03)));
    assert_eq!(expectation(&capped), Expectation::Refuses);
    expect_refusal(&capped, &m, "FloatingRateNote");
}

/// Each leg reads the curve its own coupons name, so a curve
/// the market demanded is a curve the table used.
#[test]
fn each_leg_reads_the_curve_its_coupons_name() {
    // The spread (6M, semi-annual) leg's rows come first, then the base (3M,
    // quarterly) leg's.
    const SIX_MONTH_ROWS: usize = 10;

    let swap = tenor_basis(0.0015);
    let rates_at = |three_month: f64| -> Vec<f64> {
        let m = eur_market(three_month, 0.0250);
        numbers(&records_of(&swap, &m).expect("a table"), "rate").to_vec()
    };
    let at_205 = rates_at(0.0205);
    let at_100 = rates_at(0.0100);
    assert_eq!(
        at_205.len(),
        30,
        "ten semi-annual rows then twenty quarterly"
    );

    assert_eq!(
        at_205[..SIX_MONTH_ROWS],
        at_100[..SIX_MONTH_ROWS],
        "moving the 3M curve must not move the 6M leg"
    );
    // The first 3M coupon fixed two business days before it accrued — on
    // the valuation date — so it reads the published print whatever the
    // curve does; the second is the first projected one.
    assert_eq!(
        at_205[SIX_MONTH_ROWS], at_100[SIX_MONTH_ROWS],
        "the realised 3M reset is the store's, not the curve's"
    );
    assert_ne!(
        at_205[SIX_MONTH_ROWS + 1],
        at_100[SIX_MONTH_ROWS + 1],
        "moving the 3M curve must move the 3M leg"
    );
}

/// The fixed side reports the rate it accrues at and the amount
/// it actually pays, and those are different numbers.
#[test]
fn the_zero_coupon_swap_reports_what_it_accrues_not_a_simple_flow() {
    // The 3M curve flat at zero, so the float side is worth nothing and the
    // fixed side is the whole value.
    let m = eur_market(0.0, 0.0250);
    let swap = zcs(0.02);
    let records = records_of(&swap, &m).expect("a table");

    let kinds = text(&records, "kind");
    let amounts = numbers(&records, "amount");
    let rates = numbers(&records, "rate");
    let years = numbers(&records, "year_fraction");
    let payments = dates(&records, "payment_date");

    // The fixed leg: one reset row carrying the contract rate and nothing else,
    // then the payment.
    assert_eq!(kinds[0], "Fixed");
    assert_eq!(rates[0], 0.02, "the reset row carries the contract rate");
    assert_eq!(years[0], 5.0, "over the whole life, on 30/360");
    assert!(amounts[0].is_nan(), "and pays nothing itself");
    assert!(payments[0].is_none(), "so it has no payment date");

    assert_eq!(kinds[1], "Settlement");
    let compounded = NOTIONAL * (1.02_f64.powf(5.0) - 1.0);
    assert!(
        (amounts[1] - compounded).abs() < 1e-6,
        "the settlement pays N·((1+K)^tau − 1) = {compounded}, got {}",
        amounts[1]
    );
    let simple = NOTIONAL * 0.02 * 5.0;
    assert!(
        (amounts[1] - simple).abs() > 4_000.0,
        "and the simple flow {simple} is materially different money, so this bites"
    );
    assert!(rates[1].is_nan(), "a settlement row states no rate");
    assert!(years[1].is_nan(), "and no year fraction");

    // The whole table is the whole trade.
    let npv = npv_of(&swap, &m);
    assert!(
        (pv_sum(&records) - npv).abs() < 1e-8,
        "the rows sum to {}, the swap is worth {npv}",
        pv_sum(&records)
    );
}

/// The swap's sign is the table's sign: each of a zero-coupon swap's legs
/// carries its own direction, so the table reports the fixed side on the side
/// of the trade the swap's `side` names.
#[test]
fn the_zero_coupon_swaps_table_carries_the_swaps_sign() {
    let m = eur_market(0.0205, 0.0250);
    let payer = zcs(0.02);
    let records = records_of(&payer, &m).expect("a table");
    let kinds = text(&records, "kind");
    let directions = text(&records, "direction");
    let pvs = numbers(&records, "pv");

    // The fixed side is paid, the floating received.
    assert_eq!(directions[0], "pay", "a payer pays fixed");
    assert_eq!(kinds[0], "Fixed");
    let fixed_settlement = kinds
        .iter()
        .position(|k| k == "Settlement")
        .expect("a settlement row");
    assert!(
        pvs[fixed_settlement] < 0.0,
        "the fixed settlement is an outflow for a payer, got {}",
        pvs[fixed_settlement]
    );

    // And a receiver is the mirror of it, row for row.
    let receiver = AnyInstrument::Zcs(Box::new(zcs_swap(0.02).with_side(helixrs::Side::Receiver)));
    let mirrored = records_of(&receiver, &m).expect("a table");
    for (a, b) in pvs.iter().zip(numbers(&mirrored, "pv")) {
        assert!(
            (a + b).abs() < 1e-9 || (a.is_nan() && b.is_nan()),
            "a receiver's rows are a payer's negated: {a} against {b}"
        );
    }
}

/// A seasoned trade reports what is still owed, rather than raising on a
/// payment already made.
#[test]
fn a_seasoned_trade_reports_what_is_still_owed() {
    let seasoned = swap_builder_on_index(d(2024, 1, 8), d(2031, 1, 6), EUR3M)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.025)
        .build()
        .expect("well specified");
    let m = eur_market(0.0205, 0.0250).with_fixings(fixings_for(&seasoned, valuation(), 0.0205));

    let records = records_of(&seasoned, &m).expect("a seasoned trade still has a table");
    let payments = dates(&records, "payment_date");
    assert!(!payments.is_empty(), "and it is not empty");
    assert!(
        payments.iter().all(|p| p.is_none_or(|d| d > valuation())),
        "every row it reports is still owed"
    );

    let coupons: usize = seasoned
        .legs()
        .expect("legs")
        .iter()
        .map(|l| l.coupons().len())
        .sum();
    assert!(
        payments.len() < coupons,
        "the paid coupons are dropped: {} rows against {coupons} coupons",
        payments.len()
    );

    let npv = npv_of(&seasoned, &m);
    assert!(
        (pv_sum(&records) - npv).abs() <= 1e-8 * npv.abs().max(1.0),
        "and it still reconciles: {} against {npv}",
        pv_sum(&records)
    );
}

// --- the guard bites ----------------------------------------------------------

/// Each wrong construction, tried in turn, breaks the reconciliation — so the
/// check above is measuring something. A guard that would pass either way is
/// decoration.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one guard per wrong construction, each asserting the \
              reconciliation breaks; the list is the point"
)]
fn each_wrong_construction_breaks_the_reconciliation() {
    let m = eur_market(0.0205, 0.0250);

    // 1. One curve for the whole table — the case
    // `each_leg_reads_the_curve_its_coupons_name` covers. With only the first
    // leg's key paired, the second leg's coupons find no curve and say so
    // rather than silently taking the first leg's. A refusal is the stronger
    // outcome.
    {
        let swap = tenor_basis(0.0015);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&swap.risk_factors().expect("declares"))
            .expect("resolves");
        let factors = swap.risk_factors().expect("declares");
        let one_curve = Projections::of(
            factors.projection.expect("a first index"),
            resolved.fwd.as_ref().expect("a first curve") as &dyn YieldCurve<f64>,
        );
        let outcome = cashflow_records(
            &swap.legs().expect("legs"),
            &resolved.disc,
            &one_curve,
            &resolved.fixings,
            resolved.as_of,
        );
        let err = outcome.expect_err(
            "a table-wide curve must not silently serve the second leg, \
             or the per-coupon lookup is untested",
        );
        assert!(
            err.to_string().contains("forward curve"),
            "and it says which: {err}"
        );
    }

    // 2. A zero-coupon leg told to pay per coupon.
    {
        let swap = zcs_swap(0.02);
        let summed = Leg::new(swap.floating.coupons().to_vec(), swap.floating.direction());
        let compounded = swap.floating.clone();
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let instrument = AnyInstrument::Zcs(Box::new(swap.clone()));
        let resolved = view
            .resolve(&instrument.risk_factors().expect("declares"))
            .expect("resolves");
        let projections = Projections::of(
            EUR3M,
            resolved.fwd.as_ref().expect("a curve") as &dyn YieldCurve<f64>,
        );
        let per_coupon = pv_sum(
            &cashflow_records(
                &[&summed],
                &resolved.disc,
                &projections,
                &resolved.fixings,
                resolved.as_of,
            )
            .expect("a table"),
        );
        let accumulated = pv_sum(
            &cashflow_records(
                &[&compounded],
                &resolved.disc,
                &projections,
                &resolved.fixings,
                resolved.as_of,
            )
            .expect("a table"),
        );
        assert!(
            (per_coupon - accumulated).abs() > 1.0,
            "summing a zero-coupon strip must differ from compounding it, or the \
             accumulation branch is untested: {per_coupon} against {accumulated}"
        );
    }

    // 3. A note whose leg has lost its redemption.
    {
        let note = frn();
        let instrument = AnyInstrument::FloatingRateNote(Box::new(note.clone()));
        let whole = pv_sum(&records_of(&instrument, &m).expect("a table"));
        let couponless: Vec<_> = note
            .coupons
            .coupons()
            .iter()
            .filter(|c| !matches!(c, helixrs::AnyCoupon::Redemption(_)))
            .cloned()
            .collect();
        let stripped = Leg::new(couponless, note.coupons.direction());
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&instrument.risk_factors().expect("declares"))
            .expect("resolves");
        let coupons_only = pv_sum(
            &cashflow_records(
                &[&stripped],
                &resolved.disc,
                &Projections::of(
                    EUR3M,
                    resolved.fwd.as_ref().expect("a curve") as &dyn YieldCurve<f64>,
                ),
                &resolved.fixings,
                resolved.as_of,
            )
            .expect("a table"),
        );
        assert!(
            whole - coupons_only > NOTIONAL / 2.0,
            "dropping the redemption must cost a discounted face, or its presence is untested"
        );
    }

    // 4. A zero-coupon swap's fixed leg put on the receive side.
    {
        let swap = zcs_swap(0.02);
        let receive_oriented = swap.fixed.clone().flipped();
        assert!(
            swap.fixed.direction() != receive_oriented.direction(),
            "the flip is a real change"
        );
        let instrument = AnyInstrument::Zcs(Box::new(swap.clone()));
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&instrument.risk_factors().expect("declares"))
            .expect("resolves");
        let projections = Projections::of(
            EUR3M,
            resolved.fwd.as_ref().expect("a curve") as &dyn YieldCurve<f64>,
        );
        let right = pv_sum(
            &cashflow_records(
                &[&swap.fixed],
                &resolved.disc,
                &projections,
                &resolved.fixings,
                resolved.as_of,
            )
            .expect("a table"),
        );
        let wrong = pv_sum(
            &cashflow_records(
                &[&receive_oriented],
                &resolved.disc,
                &projections,
                &resolved.fixings,
                resolved.as_of,
            )
            .expect("a table"),
        );
        assert!(
            (right + wrong).abs() < 1e-9 && right.abs() > 1.0,
            "a receive-oriented fixed leg reports the opposite sign: {right} against {wrong}"
        );
    }
}

// --- the lookup's edges -------------------------------------------------------

/// A coupon whose reset has passed reads its published fixing and needs no
/// curve at all, so an empty pairing is not an error for it.
#[test]
fn a_realised_coupon_needs_no_curve_paired() {
    let seasoned = swap_builder_on_index(d(2024, 1, 8), d(2031, 1, 6), EUR3M)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.025)
        .build()
        .expect("well specified");
    let fixings = fixings_for(&seasoned, valuation(), 0.0205);
    let disc = flat(0.03);
    let fx = helixrs::FxRates::new();
    let view = PricingView::<f64>::discounted_by(eur_key(), &disc, &fixings, &fx);

    let legs = seasoned.legs().expect("legs");
    let realised: Vec<helixrs::AnyCoupon> = legs[1]
        .coupons()
        .iter()
        .filter(|c| {
            c.fixing_date().is_some_and(|r| r <= valuation()) && c.payment_date() > valuation()
        })
        .cloned()
        .collect();
    assert!(
        !realised.is_empty(),
        "the fixture must season a live coupon"
    );

    let leg = Leg::new(realised, legs[1].direction());
    let records = leg_cashflow_records(
        &leg,
        &view.disc,
        &Projections::none(),
        &view.fixings,
        valuation(),
    )
    .expect("a realised coupon needs no projection curve");
    assert_eq!(numbers(&records, "rate")[0], 0.0205, "it read the fixing");
}

/// A coupon that must project and has no curve raises the pricing path's own
/// missing-curve refusal, not one specific to the pairing.
#[test]
fn an_unprojectable_coupon_raises_the_existing_refusal() {
    let forward = swap_builder_on_index(d(2027, 1, 6), d(2031, 1, 6), EUR3M)
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(0.025)
        .build()
        .expect("well specified");
    let disc = flat(0.03);
    let store = FixingStore::new();
    let fx = helixrs::FxRates::new();
    let view = PricingView::<f64>::discounted_by(eur_key(), &disc, &store, &fx);

    let err = cashflow_records(
        &forward.legs().expect("legs"),
        &view.disc,
        &Projections::none(),
        &view.fixings,
        valuation(),
    )
    .expect_err("an unfixed floating coupon cannot project without a curve");
    assert!(
        err.to_string().contains("forward curve"),
        "the refusal must be the coupon's own: {err}"
    );
}

/// The collateral key a directly-built pricing view declares. This fixture
/// holds its curve rather than resolving it, so the key names the pin it would
/// have used. `'static` because the view borrows it.
fn eur_key() -> &'static helixrs::CollateralSpec {
    static KEY: std::sync::OnceLock<helixrs::CollateralSpec> = std::sync::OnceLock::new();
    KEY.get_or_init(|| "EUR".parse().expect("total"))
}

// --- which leg, which index ------------------------------------------------------

fn instrument_records(instrument: &AnyInstrument, m: &MarketContext) -> Records {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&instrument.risk_factors().expect("declares"))
        .expect("resolves");
    helixrs::instrument_cashflow_records(instrument, &resolved).expect("a table")
}

/// A basis swap's two `Ibor` legs split by column, not by row order: each row
/// names its leg and the index it resets on.
#[test]
fn each_row_names_its_leg_and_index() {
    let swap = tenor_basis(0.0015);
    let table = instrument_records(&swap, &eur_market(0.0205, 0.0250));
    let legs = numbers(&table, "leg");
    let indices = text(&table, "index");
    for (leg, declared) in (0u32..).zip(swap.legs().expect("two legs")) {
        let code = declared.coupons()[0].index().expect("a floating leg");
        let rows: Vec<_> = legs
            .iter()
            .zip(indices)
            .filter(|(l, _)| **l == f64::from(leg))
            .collect();
        assert_eq!(rows.len(), declared.coupons().len(), "leg {leg}'s rows");
        assert!(rows.iter().all(|(_, i)| *i == code), "leg {leg} on {code}");
    }

    let table = instrument_records(&bond(bullet()), &eur_market(0.0205, 0.0250));
    assert!(text(&table, "index").iter().all(String::is_empty));
}

/// A FRA tables its one settlement, paid on the accrual start, worth its `npv`;
/// once the start has passed it has none.
#[test]
fn a_fra_tables_its_settlement() {
    let AnyTemplate::Fra(t) = registry::lookup("EUR-EURIBOR-3M-FRA").expect("registered") else {
        panic!("a FRA template")
    };
    let fra = helixrs::ForwardRateAgreement::from_template(
        &t,
        valuation(),
        Some(Period::new(6, PeriodUnit::Month)),
        NOTIONAL,
        0.02,
    );
    let instrument = AnyInstrument::Fra(fra.clone());
    let m = eur_market(0.0205, 0.0250);
    let table = instrument_records(&instrument, &m);
    assert_eq!(text(&table, "kind"), ["Settlement"]);
    assert_eq!(text(&table, "index"), [EUR3M]);
    assert_eq!(dates(&table, "payment_date"), [Some(fra.accrual_start)]);
    let npv = npv_of(&instrument, &m);
    assert!(
        (numbers(&table, "pv")[0] - npv).abs() <= 1e-9 * NOTIONAL,
        "pv is npv"
    );
    assert!(npv.abs() > 0.0);

    let after = fra.accrual_start + jiff::Span::new().days(1);
    let started = MarketContext::new(after)
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(flat_from(after, 0.03)),
        )
        .with_projection(EUR3M, Arc::new(flat_from(after, 0.0205)));
    let table = instrument_records(&instrument, &started);
    assert!(
        text(&table, "kind").is_empty(),
        "a settled FRA owes nothing"
    );
}
