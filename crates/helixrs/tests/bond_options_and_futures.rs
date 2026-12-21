//! Bond options and bond futures, verified: the bond yield vol registry on
//! the rate vol axis, the yield-vol → price-vol conversion with its
//! diagnostics, the two engines, parity, the reattached forward delta, the
//! deliverable-basket analytics with the repo cascade, and the reference
//! tie-outs.
//!
//! # The reference fixtures
//!
//! **Bond option**: valuation 2026-01-01, flat 4% zero curve (pillars 2028-01-01 / 2040-01-01,
//! log-linear), a USD 4% semiannual ACT/ACT.ICMA bond issued 2025-07-15
//! maturing 2030-07-15 on 1,000,000 face, an 80 bp normal bond yield vol
//! surface over expiries 0.5/5y × durations 1/12y, Hull-White `a = 0.03`,
//! `σ = 0.010`, expiry 2027-01-15 settling the same day. Recorded: forward
//! dirty **99.8747806748859**, forward yield 0.0403872457119462, forward
//! duration 3.23523380900188, price vol 2.58494613684831, expiry years
//! 1.03835616438356; the call and put struck at the forward both
//! **10,080.8381591744**; the ladder at forward ± 1/3/4; the Hull-White call
//! **12,025.3522979473** and put 12,025.3522985853; the lognormal reading of
//! the same 0.008 giving price vol 0.00104529746223804 and a call of
//! **407.1372684703**; a clean strike of 99 giving 14,827.6663104011 and a
//! 4.05% yield strike 10,256.5179003526.
//!
//! **Bond future**: valuation 2026-07-01, delivery
//! 2026-09-30, quoted 110, flat 4.2% zero curve, three USD semiannual
//! ACT/ACT.ICMA bonds issued 2025-05-15 (3% 2035-05-15 CF 0.8123, 3.5%
//! 2034-11-15 CF 0.8567, 4% 2033-08-15 CF 0.9011). Recorded rows
//! (spot clean / forward clean / gross / net / implied repo):
//! 90.8596584091 / 91.078255044 / 1.50665840908 / 1.72525504396 / −0.0336206965158;
//! 94.7673672492 / 94.904128285 / 0.530367249219 / 0.667128284953 / 0.0141173025488;
//! 98.4894575381 / 98.5341485156 / −0.631542461907 / −0.586851484444 / −0.0148907506695;
//! CTD **US0000000003**, theoretical **109.348738780996**. With a flat repo
//! curve pinned on the third ISIN its forward clean is 97.987008990070 at
//! 2% and 98.984056952716 at 6%.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.
//! They are stated at full precision. The basket's implied repos are the
//! exception: the pinned rows quote them on ACT/365, and the tie-out states how
//! the package's ACT/360 figures follow from them.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::{
    AnyInstrument, BondFuture, BondFutureError, BondFuturePosition, BondOption, BondOptionEngine,
    BondOptionError, BondStrike, Book, Callability, CallableBond, CurveId, DayCountFraction,
    Deliverable, FixedRateBond, Frequency, MarketInputId, PiecewiseDiscount, RateVolSurface,
    RepoTier, RiskAxis, Trade, VolConvention,
};

use helixrs::models::analytic::OptionKind;

use helixrs::statics::securities::{BondStatic, CouponType};

use helixrs::statics::security_master::Securities;

use helixrs::qad::FirstOrderForward;
use helixrs::{
    CollateralSpec, Curve, HullWhite, MarketContext, Priceable, PricingError, PricingRiskFactors,
    YieldCurve, coupon_bond_option, hull_white_mean_reversion_label, hull_white_sigma_label,
};

fn rel(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs().max(1e-300)
}

/// A curve from continuously compounded zero rates on Act/365F, log-linear
/// between pillars — the reference `from_zero_rates(.., "loglinear")`.
fn zero_curve(valuation: Date, pillars: &[(Date, f64)]) -> PiecewiseDiscount {
    let dfs: Vec<(Date, f64)> = pillars
        .iter()
        .map(|(date, z)| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation, *date);
            (*date, (-z * t).exp())
        })
        .collect();
    PiecewiseDiscount::from_discount_factors(valuation, &dfs).expect("curve")
}

// --- the bond option fixture ----------------------------------------------------

const FACE: f64 = 1_000_000.0;
const YIELD_VOL: f64 = 0.008;

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn expiry() -> Date {
    d(2027, 1, 15)
}

fn option_curve() -> PiecewiseDiscount {
    zero_curve(
        valuation(),
        &[(d(2028, 1, 1), 0.040), (d(2040, 1, 1), 0.040)],
    )
}

fn underlying() -> CallableBond {
    CallableBond::new(
        FixedRateBond::bullet(
            usd(),
            d(2025, 7, 15),
            d(2030, 7, 15),
            0.04,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            FACE,
        )
        .expect("well formed"),
        vec![],
    )
}

fn yield_vols(vol: f64, convention: VolConvention) -> RateVolSurface {
    RateVolSurface::new(
        vec![0.5, 5.0],
        vec![1.0, 12.0],
        &[vec![vol, vol], vec![vol, vol]],
        convention,
    )
    .expect("well formed")
}

fn option_market_with(curve: PiecewiseDiscount, convention: VolConvention) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(Curve::Piecewise(curve)),
        )
        .with_bond_yield_vols("USD", yield_vols(YIELD_VOL, convention))
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), 0.010)
}

fn option_market() -> MarketContext {
    option_market_with(option_curve(), VolConvention::Normal)
}

const FORWARD: f64 = 99.874_780_674_885_9;

fn call(strike: BondStrike) -> BondOption {
    BondOption::new(underlying(), expiry(), strike, OptionKind::Call).expect("well formed")
}
fn put(strike: BondStrike) -> BondOption {
    BondOption::new(underlying(), expiry(), strike, OptionKind::Put).expect("well formed")
}

fn npv<P: Priceable<f64>>(p: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&p.risk_factors().expect("declares"))
        .expect("resolves");
    p.npv(&resolved).expect("prices")
}

fn npv_result<P: Priceable<f64>>(p: &P, m: &MarketContext) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&p.risk_factors()?)?;
    p.npv(&resolved)
}

/// The forward the fixture strikes at, and every diagnostic beside it.
#[test]
fn the_forward_and_diagnostics_tie_out() {
    let m = option_market();
    let o = call(BondStrike::Dirty(100.0));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&o.risk_factors().expect("declares"))
        .expect("resolves");
    let (_, diag) = o.npv_with_diagnostics(&resolved).expect("prices");
    assert!(
        rel(diag.forward_dirty, FORWARD) < 1e-12,
        "{}",
        diag.forward_dirty
    );
    assert!(rel(diag.forward_yield, 0.040_387_245_711_946_2) < 1e-10);
    assert!(rel(diag.forward_duration, 3.235_233_809_001_88) < 1e-10);
    assert!(rel(diag.price_vol, 2.584_946_136_848_31) < 1e-10);
    assert_eq!(diag.yield_vol, YIELD_VOL);
    assert_eq!(diag.accrued_at_exercise, 0.0);
    assert!(rel(diag.expiry_years, 1.038_356_164_383_56) < 1e-12);
    assert!(rel(diag.dirty_strike, 100.0) < 1e-15);
    // The conversion is the stated product.
    assert!(
        rel(
            diag.price_vol,
            diag.yield_vol * diag.forward_duration * diag.forward_dirty
        ) < 1e-14
    );
}

/// The premiums: struck at the forward, along the ladder, under Hull-White,
/// under the lognormal reading, and for the clean and yield strike forms.
#[test]
fn the_premiums_tie_out() {
    let m = option_market();
    let atm_call = npv(&call(BondStrike::Dirty(FORWARD)), &m);
    let atm_put = npv(&put(BondStrike::Dirty(FORWARD)), &m);
    assert!(rel(atm_call, 10_080.838_159_174_4) < 1e-10, "{atm_call}");
    assert!(rel(atm_put, 10_080.838_159_174_4) < 1e-10, "{atm_put}");
    for (offset, want_call, want_put) in [
        (-4.0, 39_082.417_455_488_1, 709.758_196_498_1),
        (-3.0, 30_384.093_494_335, 1_604.599_050_092_5),
        (-1.0, 15_595.288_662_663_8, 6_002.123_847_916_3),
        (1.0, 6_002.123_847_916_3, 15_595.288_662_663_8),
        (3.0, 1_604.599_050_092_5, 30_384.093_494_335),
        (4.0, 709.758_196_498_1, 39_082.417_455_488_1),
    ] {
        let k = BondStrike::Dirty(FORWARD + offset);
        assert!(rel(npv(&call(k), &m), want_call) < 1e-9, "call at {offset}");
        assert!(rel(npv(&put(k), &m), want_put) < 1e-9, "put at {offset}");
    }
    let hw_call = npv(
        &call(BondStrike::Dirty(FORWARD)).with_engine(BondOptionEngine::HullWhite),
        &m,
    );
    let hw_put = npv(
        &put(BondStrike::Dirty(FORWARD)).with_engine(BondOptionEngine::HullWhite),
        &m,
    );
    assert!(rel(hw_call, 12_025.352_297_947_3) < 1e-9, "{hw_call}");
    assert!(rel(hw_put, 12_025.352_298_585_3) < 1e-9, "{hw_put}");
    let lognormal = option_market_with(option_curve(), VolConvention::Lognormal);
    let ln_call = npv(&call(BondStrike::Dirty(FORWARD)), &lognormal);
    assert!(rel(ln_call, 407.137_268_470_3) < 1e-9, "{ln_call}");
    assert!(
        rel(
            npv(&call(BondStrike::Clean(99.0)), &m),
            14_827.666_310_401_1
        ) < 1e-9
    );
    assert!(
        rel(
            npv(&call(BondStrike::Yield(0.0405)), &m),
            10_256.517_900_352_6
        ) < 1e-9
    );
}

/// Every strike form resolves to one dirty strike: the three spellings of
/// the same strike price identically.
#[test]
fn every_strike_form_resolves_to_one_dirty_strike() {
    let m = option_market();
    let bond = underlying().bond;
    let settle = expiry();
    let dirty = 98.5;
    let clean = dirty - bond.accrued(settle);
    let y = helixrs::instruments::bonds::yield_from_dirty_price(
        &bond,
        dirty,
        settle,
        helixrs::statics::conventions::YieldBasis::compounded(Frequency::SemiAnnual),
    )
    .expect("a yield");
    let a = npv(&call(BondStrike::Dirty(dirty)), &m);
    let b = npv(&call(BondStrike::Clean(clean)), &m);
    let c = npv(&call(BondStrike::Yield(y)), &m);
    assert!(rel(a, b) < 1e-12 && rel(a, c) < 1e-9, "{a} {b} {c}");
}

/// Call − put is the discounted forward contract, `DF(expiry)·(F − K)·face/100`.
#[test]
fn put_call_parity_holds_against_the_discounted_forward() {
    let m = option_market();
    let df = option_curve().view::<f64>().discount(expiry()).expect("df");
    for offset in [-3.0, 0.0, 3.0] {
        let k = FORWARD + offset;
        let got = npv(&call(BondStrike::Dirty(k)), &m) - npv(&put(BondStrike::Dirty(k)), &m);
        let want = df * (FORWARD - k) * FACE / 100.0;
        assert!((got - want).abs() < 1e-6, "{got} vs {want}");
    }
}

/// Settling after expiry, the strike changes hands on the settlement date, so
/// call − put is the forward contract discounted from there:
/// `DF(S)·(F_S − K)·face/100`, `F_S` the forward dirty price to settlement —
/// under both engines. Discounting from the expiry, or paying the strike on
/// it, charged the holder for paying early.
#[test]
fn a_later_settlement_discounts_the_strike_from_it() {
    let m = option_market();
    let settlement = d(2027, 1, 22);
    let df = option_curve()
        .view::<f64>()
        .discount(settlement)
        .expect("df");
    let at = |strike: f64, kind: OptionKind, engine: BondOptionEngine| {
        BondOption::new(underlying(), expiry(), BondStrike::Dirty(strike), kind)
            .expect("well formed")
            .settling_on(settlement)
            .expect("after expiry")
            .with_engine(engine)
    };
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let probe = at(100.0, OptionKind::Call, BondOptionEngine::YieldVol);
    let resolved = view
        .resolve(&probe.risk_factors().expect("declares"))
        .expect("resolves");
    let forward = probe
        .npv_with_diagnostics(&resolved)
        .expect("prices")
        .1
        .forward_dirty;
    for engine in [BondOptionEngine::YieldVol, BondOptionEngine::HullWhite] {
        for offset in [-3.0, 0.0, 3.0] {
            let k = forward + offset;
            let got = npv(&at(k, OptionKind::Call, engine), &m)
                - npv(&at(k, OptionKind::Put, engine), &m);
            let want = df * (forward - k) * FACE / 100.0;
            assert!(
                (got - want).abs() < 1e-6,
                "{engine:?} at {k}: {got} vs {want}"
            );
        }
    }
}

/// The Hull-White engine through the seam is the kernel on the same
/// resolved inputs, bit for bit, and it never asks for the surface.
#[test]
fn the_hull_white_engine_is_the_kernel() {
    let m = option_market();
    let o = call(BondStrike::Dirty(FORWARD)).with_engine(BondOptionEngine::HullWhite);
    let factors = o.risk_factors().expect("declares");
    assert_eq!(factors.bond_yield_vol, None);
    assert_eq!(factors.hull_white, Some(usd()));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&factors).expect("resolves");
    let through_seam = o.npv(&resolved).expect("prices");
    let (dates, coupons): (Vec<Date>, Vec<f64>) = o
        .bond
        .bond
        .dated_flows_per_100(expiry())
        .into_iter()
        .map(|(date, amount)| (date, amount / 100.0))
        .unzip();
    let direct = coupon_bond_option(
        &HullWhite::new(0.03, 0.010).expect("model").lift::<f64>(),
        &resolved.disc,
        expiry(),
        &dates,
        &coupons,
        FORWARD / 100.0,
        OptionKind::Call,
    )
    .expect("kernel")
        * FACE;
    assert_eq!(through_seam.to_bits(), direct.to_bits());
}

/// Vega lands on the bond yield vol registry's nodes and nowhere else on
/// the axis; a market with only a swaption surface refuses the option.
#[test]
fn vega_lands_on_the_bond_yield_vol_nodes_only() {
    let m = option_market().with_swaption_vols(usd(), yield_vols(0.01, VolConvention::Normal));
    let book = Book::new().with(Trade::new(
        "BO",
        AnyInstrument::BondOption(Box::new(call(BondStrike::Dirty(FORWARD)))),
        1.0,
    ));
    let (value, risk) = book.risk_on(&m).expect("values and risks");
    assert!(rel(value, 10_080.838_159_174_4) < 1e-10);
    let axis = risk.on_axis(RiskAxis::RateVol);
    assert!(!axis.is_empty());
    assert!(
        axis.iter()
            .all(|e| matches!(e.id, MarketInputId::BondYieldVolNode { .. })),
        "{axis:?}"
    );
    // ATM Bachelier vega per unit yield vol: DF·D·F·√T·φ(0)·face/100 — the
    // node vegas sum to it (a flat surface's interpolation weights sum to one).
    let df = option_curve().view::<f64>().discount(expiry()).expect("df");
    let t: f64 = 1.038_356_164_383_56;
    let want =
        df * 3.235_233_809_001_88 * FORWARD * t.sqrt() * 0.398_942_280_401_432_7 * FACE / 100.0;
    let got = risk.total_on(RiskAxis::RateVol);
    assert!(rel(got, want) < 1e-6, "{got} vs {want}");

    let swaptions_only = MarketContext::new(valuation())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(Curve::Piecewise(option_curve())),
        )
        .with_swaption_vols(usd(), yield_vols(0.01, VolConvention::Normal));
    assert_eq!(
        npv_result(&call(BondStrike::Dirty(FORWARD)), &swaptions_only).expect_err("no registry"),
        PricingError::MissingBondYieldVols {
            key: "USD".to_owned()
        }
    );
}

/// The discount-curve delta from the risk pass agrees with a bump of the
/// curve's parameters — the reattached `(y, D)` carry the forward's adjoints
/// through the vol read and the price-vol conversion.
#[test]
fn the_curve_delta_agrees_with_a_bump() {
    let curve = option_curve();
    let o = call(BondStrike::Dirty(FORWARD + 3.0)); // out of the money: the vol channel dominates
    let book = Book::new().with(Trade::new(
        "BO",
        AnyInstrument::BondOption(Box::new(o.clone())),
        1.0,
    ));
    let (_, risk) = book.risk_on(&option_market()).expect("risks");
    let id = CurveId::Discount(CollateralSpec::Currency(usd()));
    let entries = risk.on_curve(&id);
    assert_eq!(entries.len(), 2);
    let params = curve.parameters().to_vec();
    for entry in entries {
        let MarketInputId::CurveNode { node_index, .. } = &entry.id else {
            panic!("a pillar")
        };
        let h = 1e-6 * params[*node_index].abs();
        let priced_at = |bump: f64| {
            let mut p = params.clone();
            p[*node_index] += bump;
            let bumped = curve.with_parameters(&p).expect("same count");
            npv(&o, &option_market_with(bumped, VolConvention::Normal))
        };
        let fd = (priced_at(h) - priced_at(-h)) / (2.0 * h);
        assert!(
            rel(entry.value, fd) < 1e-5,
            "node {node_index}: risk {} vs bump {fd}",
            entry.value
        );
    }
}

/// Values are bit-identical across modes, and the forward carried on a repo
/// curve equal to the discount curve is bit-identical to the fallback.
#[test]
fn values_are_identical_across_modes_and_carry_curves() {
    let m = option_market();
    for engine in [BondOptionEngine::YieldVol, BondOptionEngine::HullWhite] {
        let o = call(BondStrike::Dirty(FORWARD)).with_engine(engine);
        let passive = npv(&o, &m);
        let lifted = m.lift::<FirstOrderForward<f64>>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&o.risk_factors().expect("declares"))
            .expect("resolves");
        let forward_value =
            <BondOption as Priceable<FirstOrderForward<f64>>>::npv(&o, &resolved).expect("prices");
        assert_eq!(
            passive.to_bits(),
            forward_value.value().to_bits(),
            "{engine:?}"
        );
        let book = Book::new().with(Trade::new(
            "BO",
            AnyInstrument::BondOption(Box::new(o)),
            1.0,
        ));
        let (active, _) = book.risk_on(&m).expect("risks");
        assert_eq!(passive.to_bits(), active.to_bits(), "{engine:?}");
    }
    let with_repo_curve =
        option_market().with_repo_curve("UST", Arc::new(Curve::Piecewise(option_curve())));
    let financed = call(BondStrike::Dirty(FORWARD)).financed_on("UST");
    assert_eq!(
        npv(&financed, &with_repo_curve).to_bits(),
        npv(&call(BondStrike::Dirty(FORWARD)), &m).to_bits()
    );
}

/// Construction refuses what the engines cannot price; an expired option is
/// worth nothing.
#[test]
fn construction_is_validated() {
    let callable = CallableBond::new(
        underlying().bond,
        vec![Callability::call(d(2028, 7, 15), 100.0)],
    );
    assert_eq!(
        BondOption::new(
            callable,
            expiry(),
            BondStrike::Dirty(100.0),
            OptionKind::Call
        )
        .err(),
        Some(BondOptionError::CallableUnderlying)
    );
    assert_eq!(
        BondOption::new(
            underlying().issued_by("ACME/SeniorUnSec/XR14/USD".parse().unwrap()),
            expiry(),
            BondStrike::Dirty(100.0),
            OptionKind::Call
        )
        .err(),
        Some(BondOptionError::CreditTaggedUnderlying)
    );
    assert_eq!(
        BondOption::new(
            underlying(),
            expiry(),
            BondStrike::Dirty(f64::NAN),
            OptionKind::Call
        )
        .err(),
        Some(BondOptionError::NonFiniteStrike)
    );
    assert!(matches!(
        BondOption::new(
            underlying(),
            d(2030, 7, 15),
            BondStrike::Dirty(100.0),
            OptionKind::Call
        ),
        Err(BondOptionError::ExpiryNotBeforeMaturity { .. })
    ));
    assert!(matches!(
        call(BondStrike::Dirty(100.0)).settling_on(d(2027, 1, 14)),
        Err(BondOptionError::SettlementBeforeExpiry { .. })
    ));
    let expired = BondOption::new(
        underlying(),
        d(2025, 12, 1),
        BondStrike::Dirty(100.0),
        OptionKind::Call,
    )
    .expect("valid at construction");
    assert_eq!(npv(&expired, &option_market()), 0.0);
}

// --- the bond future fixture ----------------------------------------------------

fn future_valuation() -> Date {
    d(2026, 7, 1)
}
fn delivery() -> Date {
    d(2026, 9, 30)
}
const FUTURES_PRICE: f64 = 110.0;

fn basket() -> [(&'static str, f64, f64, Date); 3] {
    [
        ("US0000000001", 0.8123, 0.030, d(2035, 5, 15)),
        ("US0000000002", 0.8567, 0.035, d(2034, 11, 15)),
        ("US0000000003", 0.9011, 0.040, d(2033, 8, 15)),
    ]
}

fn statics() -> Securities {
    let mut s = Securities::default();
    for (isin, _, coupon, maturity) in basket() {
        s.insert(
            isin,
            BondStatic::new(helixrs::BondStaticTerms {
                instrument_id: isin.into(),
                currency: helixrs::Currency::USD,
                coupon_rate: coupon,
                coupon_type: CouponType::Fixed,
                day_count: DayCountFraction::ActActIcma,
                payment_frequency: Frequency::SemiAnnual,
                face_amount: 100.0,
                issue: d(2025, 5, 15),
                maturity,
            })
            .with_settlement_days(1),
        );
    }
    s
}

fn future_curve(level: f64) -> Curve {
    Curve::Piecewise(zero_curve(future_valuation(), &[(d(2036, 1, 1), level)]))
}

fn future_market() -> MarketContext {
    MarketContext::new(future_valuation()).with_discount(
        CollateralSpec::Currency(usd()),
        Arc::new(future_curve(0.042)),
    )
}

fn future() -> BondFuture {
    BondFuture::new(
        delivery(),
        basket()
            .iter()
            .map(|(i, cf, _, _)| ((*i).to_owned(), *cf))
            .collect(),
    )
    .expect("well formed")
}

#[test]
fn bond_future_keys_preserve_basket_order_and_duplicates() {
    let future = BondFuture::new(
        delivery(),
        vec![("B".into(), 0.9), ("A".into(), 0.8), ("B".into(), 0.9)],
    )
    .expect("valid basket");
    assert!(future.keys().eq(["B", "A", "B"]));
}

/// Every row, the CTD and the theoretical price reproduce the recorded figures.
#[test]
fn the_basket_analysis_ties_out() {
    let a = future()
        .analyze(&future_market(), &statics(), FUTURES_PRICE)
        .expect("analyses");
    // Implied repos differ from the recorded ones: USD quotes on ACT/360, so the
    // first two scale by 360/365 exactly; the third pays its August coupon inside
    // the window, carried to delivery, which lifts it from −1.49% to the
    // basket's highest — the CTD's, as it should be.
    let want = [
        (
            90.859_658_409_1,
            91.078_255_044,
            1.506_658_409_08,
            1.725_255_043_96,
            -0.033_160_139_029_282,
        ),
        (
            94.767_367_249_2,
            94.904_128_285,
            0.530_367_249_219,
            0.667_128_284_953,
            0.013_923_914_842_652,
        ),
        (
            98.489_457_538_1,
            98.534_148_515_6,
            -0.631_542_461_907,
            -0.586_851_484_444,
            0.065_098_456_898_019,
        ),
    ];
    assert_eq!(a.rows.len(), 3);
    for (row, (spot, fwd, gross, net, repo)) in a.rows.iter().zip(want) {
        assert!(rel(row.spot_clean, spot) < 1e-9, "{}", row.key);
        assert!(rel(row.forward_clean, fwd) < 1e-9, "{}", row.key);
        assert!(rel(row.basis, gross) < 1e-8, "{}", row.key);
        assert!(rel(row.net_basis, net) < 1e-8, "{}", row.key);
        assert!(
            rel(row.implied_repo, repo) < 1e-8,
            "{} {}",
            row.key,
            row.implied_repo
        );
        assert_eq!(row.carry_tier, None);
        assert_eq!(row.repo_day_count, DayCountFraction::Act360);
        // The definitions, from the row's own prices.
        assert!(
            (row.basis - (row.spot_clean - FUTURES_PRICE * row.conversion_factor)).abs() < 1e-12
        );
        assert!(
            (row.net_basis - (row.forward_clean - FUTURES_PRICE * row.conversion_factor)).abs()
                < 1e-12
        );
    }
    assert_eq!(a.ctd, "US0000000003");
    let highest = a
        .rows
        .iter()
        .max_by(|x, y| x.implied_repo.total_cmp(&y.implied_repo))
        .expect("rows");
    assert_eq!(highest.key, a.ctd);
    assert!(
        rel(a.theoretical_price, 109.348_738_780_996) < 1e-10,
        "{}",
        a.theoretical_price
    );
    // Re-quoted at its theoretical price, the CTD's net basis is zero and the
    // others' positive.
    let fair = future()
        .analyze(&future_market(), &statics(), a.theoretical_price)
        .expect("analyses");
    for row in &fair.rows {
        if row.key == fair.ctd {
            assert!(row.net_basis.abs() < 1e-12, "{}", row.net_basis);
        } else {
            assert!(row.net_basis > 0.0);
        }
    }
}

/// The carry cascade: a repo curve keyed by the ISIN is used and reported,
/// the group and currency tiers follow, and nothing pinned falls back to the
/// discount curve.
#[test]
fn the_repo_cascade_carries_the_forward() {
    for (rate, want) in [(0.020, 97.987_008_990_070), (0.060, 98.984_056_952_716)] {
        let m = future_market().with_repo_curve(
            "US0000000003",
            Arc::new(Curve::Piecewise(zero_curve(
                future_valuation(),
                &[(d(2027, 1, 1), rate), (d(2036, 1, 1), rate)],
            ))),
        );
        let a = future()
            .analyze(&m, &statics(), FUTURES_PRICE)
            .expect("analyses");
        let row = &a.rows[2];
        assert_eq!(row.carry_tier, Some(RepoTier::Security));
        assert!(rel(row.forward_clean, want) < 1e-9, "{}", row.forward_clean);
        // Implied repo reads only spot, invoice and the interim coupon:
        // unchanged by the carry.
        assert!(rel(row.implied_repo, 0.065_098_456_898_019) < 1e-8);
        assert_eq!(a.rows[0].carry_tier, None);
    }
    let by_currency = future_market().with_repo_curve("USD", Arc::new(future_curve(0.042)));
    let a = future()
        .analyze(&by_currency, &statics(), FUTURES_PRICE)
        .expect("analyses");
    assert!(
        a.rows
            .iter()
            .all(|r| r.carry_tier == Some(RepoTier::Currency))
    );
    let mut grouped = statics();
    grouped.insert(
        "US0000000001",
        BondStatic::new(helixrs::BondStaticTerms {
            instrument_id: "US0000000001".into(),
            currency: helixrs::Currency::USD,
            coupon_rate: 0.030,
            coupon_type: CouponType::Fixed,
            day_count: DayCountFraction::ActActIcma,
            payment_frequency: Frequency::SemiAnnual,
            face_amount: 100.0,
            issue: d(2025, 5, 15),
            maturity: d(2035, 5, 15),
        })
        .with_repo_group("GC:USD"),
    );
    let by_group = future_market().with_repo_curve("GC:USD", Arc::new(future_curve(0.042)));
    let a = future()
        .analyze(&by_group, &grouped, FUTURES_PRICE)
        .expect("analyses");
    assert_eq!(a.rows[0].carry_tier, Some(RepoTier::Group));
    assert_eq!(a.rows[1].carry_tier, None);
}

/// The CTD is a property of the curve, not of the bond: it switches with the
/// level of rates, and the theoretical price follows it — the recorded
/// switching table.
#[test]
fn the_ctd_switches_with_the_curve() {
    let at = |level: f64| {
        let m = MarketContext::new(future_valuation()).with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(future_curve(level)),
        );
        future()
            .analyze(&m, &statics(), FUTURES_PRICE)
            .expect("analyses")
    };
    for (level, ctd, theoretical) in [
        (0.010, "US0000000003", 133.014_648_502_478),
        (0.030, "US0000000003", 117.645_082_373_530),
        (0.042, "US0000000003", 109.348_738_780_996),
        (0.070, "US0000000002", 90.929_816_039_628),
        (0.100, "US0000000002", 73.911_492_681_880),
    ] {
        let a = at(level);
        assert_eq!(a.ctd, ctd, "at {level}");
        assert!(rel(a.theoretical_price, theoretical) < 1e-10, "at {level}");
    }
}

/// Typed failures: an unregistered deliverable, a delivery in the past, a
/// degenerate factor, an empty basket.
#[test]
fn basket_failures_are_typed() {
    let unknown = BondFuture::new(delivery(), vec![("XX".to_owned(), 0.9)]).expect("built");
    assert_eq!(
        unknown
            .analyze(&future_market(), &statics(), FUTURES_PRICE)
            .expect_err("unknown"),
        BondFutureError::UnknownDeliverable {
            isin: "XX".to_owned()
        }
    );
    let past =
        BondFuture::new(d(2026, 6, 30), vec![("US0000000001".to_owned(), 0.8123)]).expect("built");
    assert!(matches!(
        past.analyze(&future_market(), &statics(), FUTURES_PRICE),
        Err(BondFutureError::DeliveryNotAfterValuation { .. })
    ));
    assert!(matches!(
        BondFuture::new(delivery(), vec![("US0000000001".to_owned(), 0.0)]),
        Err(BondFutureError::NonPositiveConversionFactor { .. })
    ));
    assert_eq!(
        BondFuture::new(delivery(), vec![]).err(),
        Some(BondFutureError::EmptyBasket)
    );
}

/// The two entry points are one analysis: resolving the basket by hand and
/// calling `analyze_resolved` reproduces `analyze` row for row.
#[test]
fn the_two_entry_points_agree() {
    let statics = statics();
    let deliverables: Vec<Deliverable> = basket()
        .iter()
        .map(|(isin, cf, _, _)| {
            let stat = statics.resolve(isin).expect("registered");
            Deliverable {
                key: (*isin).to_owned(),
                bond: FixedRateBond::from_static(&stat).expect("fixed"),
                conversion_factor: *cf,
                repo_group: stat.repo_group.clone(),
            }
        })
        .collect();
    let market = future_market().with_repo_curve("US0000000003", Arc::new(future_curve(0.020)));
    let by_isin = future()
        .analyze(&market, &statics, FUTURES_PRICE)
        .expect("analyses");
    let resolved = future()
        .analyze_resolved(&market, &deliverables, FUTURES_PRICE)
        .expect("analyses");
    assert_eq!(by_isin, resolved);
    assert_eq!(resolved.ctd, "US0000000003");
    assert_eq!(resolved.rows[2].carry_tier, Some(RepoTier::Security));
}

/// `analyze_resolved` derives the currency calibration instrument from the deliverable's own
/// bond: a row naming no key and no group still finds the currency curve.
#[test]
fn the_currency_tier_needs_no_restating() {
    let statics = statics();
    let stat = statics.resolve("US0000000001").expect("registered");
    let deliverable = Deliverable {
        key: String::new(),
        bond: FixedRateBond::from_static(&stat).expect("fixed"),
        conversion_factor: 0.8123,
        repo_group: None,
    };
    let market = future_market().with_repo_curve("USD", Arc::new(future_curve(0.020)));
    let a = future()
        .analyze_resolved(&market, std::slice::from_ref(&deliverable), FUTURES_PRICE)
        .expect("analyses");
    assert_eq!(a.rows[0].carry_tier, Some(RepoTier::Currency));
    assert_eq!(a.ctd, "");
    // With no currency curve either, the documented discount fallback.
    let bare = future()
        .analyze_resolved(
            &future_market(),
            std::slice::from_ref(&deliverable),
            FUTURES_PRICE,
        )
        .expect("analyses");
    assert_eq!(bare.rows[0].carry_tier, None);
    // An empty slice is the empty basket, on this path too.
    assert_eq!(
        future()
            .analyze_resolved(&future_market(), &[], FUTURES_PRICE)
            .err(),
        Some(BondFutureError::EmptyBasket)
    );
}

// --- the bookable position -----------------------------------------------------

/// A position over the fixture's basket, resolved through the security master
/// once — which is the whole point of the type.
fn position(contracts: f64, traded: f64) -> BondFuturePosition {
    BondFuturePosition::new(&future(), &statics(), contracts, 100_000.0, traded)
        .expect("resolves every ISIN")
}

fn position_npv(p: &BondFuturePosition, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    view.npv(&AnyInstrument::BondFuturePosition(Box::new(p.clone())))
        .expect("prices")
}

/// The position resolves its basket at construction, so an ISIN the master
/// does not hold fails *there* rather than at pricing time.
#[test]
fn a_position_resolves_its_basket_once_at_construction() {
    let unknown = BondFuture::new(delivery(), vec![("XX".to_owned(), 0.9)]).expect("built");
    assert_eq!(
        BondFuturePosition::new(&unknown, &statics(), 1.0, 100_000.0, FUTURES_PRICE)
            .expect_err("unknown"),
        BondFutureError::UnknownDeliverable {
            isin: "XX".to_owned()
        }
    );
    // And a well-formed one carries its bonds, so pricing needs no master.
    let p = position(1.0, FUTURES_PRICE);
    assert_eq!(p.deliverables.len(), basket().len());
    assert_eq!(
        p.carry_keys().len(),
        basket().len() * BondFuturePosition::CARRY_TIERS,
        "each row declares its whole carry cascade, not a preferred key from it"
    );
    assert!(p.cascade_is_well_formed());
}

/// Struck at the price its own basket implies, the position is worth nothing;
/// either side of that its sign follows `side`.
#[test]
fn a_position_at_its_model_price_is_worth_nothing() {
    let m = future_market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let probe = position(1.0, FUTURES_PRICE);
    let model: f64 = probe
        .model_price(
            &view
                .resolve(&probe.risk_factors().expect("declares"))
                .expect("resolves"),
        )
        .expect("prices");

    let at_model = position_npv(&position(10.0, model), &m);
    assert!(
        at_model.abs() < 1e-6,
        "struck at its model price the position is worth {at_model:e}"
    );

    let long_cheap = position_npv(&position(10.0, model - 1.0), &m);
    let short_cheap = position_npv(
        &position(10.0, model - 1.0).with_position(helixrs::Position::Short),
        &m,
    );
    assert!(long_cheap > 0.0, "long below the model price gains");
    assert!((long_cheap + short_cheap).abs() < 1e-6, "the sides mirror");
}

/// The payoff is **undiscounted**: the value is exactly the price difference
/// scaled by the point value, with no discount factor anywhere in it.
#[test]
fn a_position_settles_variation_margin_rather_than_a_discounted_claim() {
    let m = future_market();
    let p = position(10.0, 108.0);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("its own layout");
    let model: f64 = p
        .model_price(
            &view
                .resolve(&p.risk_factors().expect("declares"))
                .expect("resolves"),
        )
        .expect("prices");

    let expected =
        helixrs::TradeSide::sign(p.position) * p.price_point_value() * (model - p.traded_price);
    assert_eq!(
        position_npv(&p, &m),
        expected,
        "a discount factor crept into a margined payoff"
    );
    assert!((p.price_point_value() - 10_000.0).abs() < 1e-9);
}

/// A book of bonds hedged with a future reports the *hedged* risk. Before the
/// position was bookable the hedge could not be represented at all, so the
/// report was the unhedged risk with nothing raised.
#[test]
fn a_hedged_book_reports_the_hedge() {
    let m = future_market();
    let bond = statics().resolve("US0000000001").expect("registered");
    let held = AnyInstrument::Callable(Box::new(CallableBond::new(
        FixedRateBond::from_static(&bond).expect("a bond"),
        Vec::new(),
    )));

    let risk_of = |book: Vec<AnyInstrument>| -> f64 {
        let mut tape = helixrs::qad::Tape::<f64>::empty();
        let (_, risk) = helixrs::market::store::risk_with(&m, &mut tape, |view| {
            let mut total = helixrs::qad::Adjoint::from(0.0);
            for t in &book {
                total += view.npv(t)?;
            }
            Ok(total)
        })
        .expect("values");
        risk.total_on(RiskAxis::Rate)
    };

    let with_hedge = |contracts: f64| {
        risk_of(vec![
            held.clone(),
            AnyInstrument::BondFuturePosition(Box::new(
                position(contracts, FUTURES_PRICE).with_position(helixrs::Position::Short),
            )),
        ])
    };

    let unhedged = risk_of(vec![held.clone()]);
    assert!(unhedged.abs() > 0.0, "the bond carries rate risk");

    // Sized from the measured delta rather than guessed. Asserting only that
    // the number *moved* would pass just as well for a future that added risk
    // where it was meant to remove it, which is the failure worth catching —
    // and the position is linear in `contracts`, so one probe sizes it exactly.
    let per_contract = with_hedge(1.0) - unhedged;
    assert!(
        per_contract.abs() > 0.0,
        "the future contributed nothing to the book's rate risk"
    );
    let hedged = with_hedge(-unhedged / per_contract);
    assert!(
        hedged.abs() < unhedged.abs() * 1e-9,
        "the hedge left {hedged:e} against an unhedged {unhedged:e}"
    );
}

/// The position and the passive analytics carry every row the same way, at
/// **every tier of the cascade**.
///
/// The seam rests on this: the position resolves its
/// basket once and then names one price, the analytics resolve nothing and name
/// another, and the two are supposed to be the same number on any market both
/// can price. Collapsing the cascade to a single preferred key breaks exactly
/// one tier of it — a market holding a security-keyed repo curve carries the
/// row in the analysis and not in the
/// position, 0.61 of a price point apart, which is ~$6,100 on ten contracts and
/// has no principled explanation at all.
///
/// So the cascade is swept tier by tier rather than spot-checked. A test that
/// only exercised the currency tier would pass against that shape.
#[test]
fn the_position_and_the_analysis_carry_every_tier_alike() {
    // The group tier needs a static that declares one — the fixture's basket does
    // not, so the tier would otherwise be checked by a curve nothing reads.
    let mut grouped = statics();
    for (isin, _, coupon, maturity) in basket() {
        grouped.insert(
            isin,
            BondStatic::new(helixrs::BondStaticTerms {
                instrument_id: isin.into(),
                currency: helixrs::Currency::USD,
                coupon_rate: coupon,
                coupon_type: CouponType::Fixed,
                day_count: DayCountFraction::ActActIcma,
                payment_frequency: Frequency::SemiAnnual,
                face_amount: 100.0,
                issue: d(2025, 5, 15),
                maturity,
            })
            .with_settlement_days(1)
            .with_repo_group("GC:USD"),
        );
    }

    let mut carried = 0;
    for (tier, key, securities) in [
        (RepoTier::Security, "US0000000003", statics()),
        (RepoTier::Group, "GC:USD", grouped),
        (RepoTier::Currency, "USD", statics()),
    ] {
        let m = future_market().with_repo_curve(key, Arc::new(future_curve(0.020)));
        let analysis = future()
            .analyze(&m, &securities, FUTURES_PRICE)
            .expect("analyses");
        let p = BondFuturePosition::new(&future(), &securities, 1.0, 100_000.0, FUTURES_PRICE)
            .expect("resolves every ISIN");
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("its own layout");
        let model: f64 = p
            .model_price(
                &view
                    .resolve(&p.risk_factors().expect("declares"))
                    .expect("resolves"),
            )
            .expect("prices");

        // The tier is reached at all — otherwise the equality below is two
        // discount-curve fall backs agreeing, which proves nothing.
        assert!(
            analysis.rows.iter().any(|r| r.carry_tier == Some(tier)),
            "{tier:?}: no row carried on the curve keyed {key}, so this leg \
             checks a fall back rather than a tier"
        );
        carried += 1;

        assert_eq!(
            analysis.theoretical_price, model,
            "{tier:?}: the analysis says {} and the position says {model} for a \
             basket both resolved from the same master against the same market",
            analysis.theoretical_price
        );
    }
    assert_eq!(carried, 3, "a tier went unswept");
}

/// The implied repo carries an interim coupon to delivery at its own rate,
/// reduces to the plain carry without one, and is quoted on the currency's
/// money-market basis unless the future states another.
#[test]
fn the_implied_repo_carries_the_coupon_to_delivery() {
    let valuation = future_valuation();
    let a = future()
        .analyze(&future_market(), &statics(), FUTURES_PRICE)
        .expect("analyses");
    let bonds = statics();
    for row in &a.rows {
        let bond =
            FixedRateBond::from_static(&bonds.resolve(&row.key).expect("held")).expect("builds");
        let spot_dirty = row.spot_clean + bond.accrued(valuation);
        let invoice = FUTURES_PRICE * row.conversion_factor + bond.accrued(delivery());
        let r = row.implied_repo;
        let tau = |from: Date| DayCountFraction::Act360.year_fraction(from, delivery());
        let coupons: Vec<(Date, f64)> = bond
            .dated_flows_per_100(valuation)
            .into_iter()
            .filter(|(date, _)| *date <= delivery())
            .collect();
        let sum: f64 = coupons.iter().map(|(_, c)| c).sum();
        assert!((row.interim_coupons - sum).abs() < 1e-14, "{}", row.key);
        // Break even: P carried at r equals the invoice plus each coupon
        // carried at r from its payment.
        let carried: f64 = coupons.iter().map(|(t, c)| c * (1.0 + r * tau(*t))).sum();
        let lhs = spot_dirty * (1.0 + r * tau(valuation));
        assert!((lhs - (invoice + carried)).abs() < 1e-11, "{}", row.key);
        if coupons.is_empty() {
            let plain = (invoice - spot_dirty) / (spot_dirty * tau(valuation));
            assert!((r - plain).abs() < 1e-15, "{}", row.key);
        }
    }
    // Only the third deliverable (Feb/Aug coupons) pays inside the window.
    assert_eq!(a.rows[0].interim_coupons, 0.0);
    assert_eq!(a.rows[1].interim_coupons, 0.0);
    assert!((a.rows[2].interim_coupons - 2.0).abs() < 1e-12);

    // A stated day count wins, and rescales the rate by the basis ratio.
    let stated = future()
        .with_repo_day_count(DayCountFraction::Act365Fixed)
        .analyze(&future_market(), &statics(), FUTURES_PRICE)
        .expect("analyses");
    for (on_365, on_360) in stated.rows.iter().zip(&a.rows) {
        assert_eq!(on_365.repo_day_count, DayCountFraction::Act365Fixed);
        assert!(rel(on_365.implied_repo, on_360.implied_repo * 365.0 / 360.0) < 1e-12);
        assert_eq!(on_365.net_basis, on_360.net_basis);
    }
}

/// A GBP deliverable quotes its implied repo on ACT/365F.
#[test]
fn a_sterling_deliverable_is_quoted_on_act_365f() {
    let gbp = helixrs::Currency::new("GBP").expect("GBP");
    let bond = FixedRateBond::from_static(
        &BondStatic::new(helixrs::BondStaticTerms {
            instrument_id: "GB0000000001".into(),
            currency: helixrs::Currency::GBP,
            coupon_rate: 0.0425,
            coupon_type: CouponType::Fixed,
            day_count: DayCountFraction::ActActIcma,
            payment_frequency: Frequency::SemiAnnual,
            face_amount: 100.0,
            issue: d(2025, 6, 7),
            maturity: d(2034, 12, 7),
        })
        .with_settlement_days(1),
    )
    .expect("builds");
    let market = MarketContext::new(future_valuation())
        .with_discount(CollateralSpec::Currency(gbp), Arc::new(future_curve(0.042)));
    let future =
        BondFuture::new(delivery(), vec![("GB0000000001".to_owned(), 0.93)]).expect("valid");
    let a = future
        .analyze_resolved(
            &market,
            &[Deliverable {
                key: "GB0000000001".to_owned(),
                bond,
                conversion_factor: 0.93,
                repo_group: None,
            }],
            FUTURES_PRICE,
        )
        .expect("analyses");
    assert_eq!(a.rows[0].repo_day_count, DayCountFraction::Act365Fixed);
    assert_eq!(a.rows[0].interim_coupons, 0.0);
}

// --- an option on an amortiser ------------------------------------------------

/// The fixture bullet paying down from its fifth period: 80, 60, 40 of 100
/// alive for two periods each.
fn sinker() -> FixedRateBond {
    underlying()
        .bond
        .with_amortisation(vec![1.0, 1.0, 1.0, 1.0, 0.8, 0.8, 0.6, 0.6, 0.4, 0.4])
        .expect("a profile")
}

fn sinker_option(kind: OptionKind, expiry: Date, strike: BondStrike) -> BondOption {
    BondOption::new(CallableBond::new(sinker(), vec![]), expiry, strike, kind).expect("well formed")
}

/// The strike is quoted per 100 of the face alive at exercise and reported
/// per 100 of the original: a call less a put under the yield-vol engine is
/// the discounted forward less that strike, with nothing else in it.
#[test]
fn an_option_on_an_amortiser_is_struck_on_the_face_alive() {
    let m = option_market();
    let later = d(2028, 1, 15);
    let alive = sinker().outstanding_fraction(later);
    assert!((alive - 0.8).abs() < 1e-15, "{alive}");
    let c = sinker_option(OptionKind::Call, later, BondStrike::Clean(99.0));
    let p = sinker_option(OptionKind::Put, later, BondStrike::Clean(99.0));
    assert!(
        (c.dirty_strike() - (99.0 * 0.8 + c.accrued_at_exercise())).abs() < 1e-12,
        "{}",
        c.dirty_strike()
    );
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&c.risk_factors().expect("declares"))
        .expect("resolves");
    let (call_value, diagnostics) = c.npv_with_diagnostics(&resolved).expect("prices");
    let put_value = npv(&p, &m);
    let df = option_curve().view::<f64>().discount(later).expect("df");
    let parity = df * (diagnostics.forward_dirty - diagnostics.dirty_strike) * FACE / 100.0;
    assert!(
        (call_value - put_value - parity).abs() < 1e-8,
        "{call_value} - {put_value} vs {parity}"
    );
}

/// A profile of ones is the bullet under both engines, bit for bit.
#[test]
fn an_option_on_a_profile_of_ones_is_the_bullet() {
    let m = option_market();
    let ones = underlying()
        .bond
        .with_amortisation(vec![1.0; 10])
        .expect("ones");
    for engine in [BondOptionEngine::YieldVol, BondOptionEngine::HullWhite] {
        let on_ones = BondOption::new(
            CallableBond::new(ones.clone(), vec![]),
            expiry(),
            BondStrike::Clean(99.0),
            OptionKind::Call,
        )
        .expect("well formed")
        .with_engine(engine);
        let on_bullet = call(BondStrike::Clean(99.0)).with_engine(engine);
        assert_eq!(npv(&on_ones, &m), npv(&on_bullet, &m), "{engine:?}");
    }
}

/// Two kernels agree on an amortiser: an issuer call on one date, priced on
/// the Hull-White lattice, is the bond less a European call on it priced by
/// Jamshidian's decomposition — to the lattice's discretisation error.
#[test]
fn the_option_and_the_lattice_agree_on_an_amortiser() {
    let m = option_market();
    let call_date = d(2028, 7, 15);
    let strike = 100.0;
    let callable = CallableBond::new(sinker(), vec![Callability::call(call_date, strike)]);
    let straight = CallableBond::new(sinker(), vec![]);
    let option = sinker_option(OptionKind::Call, call_date, BondStrike::Clean(strike))
        .with_engine(BondOptionEngine::HullWhite);
    let lattice = npv(&callable, &m);
    let bond = npv(&straight, &m);
    let european = npv(&option, &m);
    assert!(european > 1_000.0, "a live option: {european}");
    let gap = lattice - (bond - european);
    // 1.2e-3 of the option here, and the same fraction on the bullet (12.2
    // on 10,077): the tree's discretisation, not the amortisation.
    assert!(
        gap.abs() < 2e-3 * european,
        "lattice {lattice} vs bond {bond} less option {european}: {gap}"
    );
}

/// The option's diagnostics over an instrument are the option's own.
#[test]
fn the_bare_diagnostics_verb_reads_as_the_options_own() {
    let option = call(BondStrike::Clean(FORWARD));
    let instrument = AnyInstrument::BondOption(Box::new(option.clone()));
    let m = option_market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&PricingRiskFactors::risk_factors(&option).expect("declares"))
        .expect("resolves");
    let (_, typed) = option.npv_with_diagnostics(&resolved).expect("prices");
    let bare = helixrs::bond_option_diagnostics(&instrument, &m).expect("prices");
    assert_eq!(bare, typed);
}

/// A surface pinned under a security's own key is the one an option naming
/// it reads; the currency's stays for every option that names none, and a
/// key the market lacks is refused by name.
#[test]
fn an_option_reads_the_surface_its_key_names() {
    let m = option_market()
        .with_bond_yield_vols("SEC1", yield_vols(2.0 * YIELD_VOL, VolConvention::Normal));
    let on_currency = call(BondStrike::Dirty(FORWARD));
    let on_security = on_currency.clone().with_yield_vol_key("SEC1");
    assert_eq!(on_currency.yield_vol_key(), "USD");
    assert_eq!(on_security.yield_vol_key(), "SEC1");
    let (ccy, sec) = (npv(&on_currency, &m), npv(&on_security, &m));
    assert!(sec > ccy, "twice the vol: {sec} against {ccy}");
    assert_eq!(
        npv_result(&on_currency.clone().with_yield_vol_key("SEC2"), &m).expect_err("no such key"),
        PricingError::MissingBondYieldVols {
            key: "SEC2".to_owned()
        }
    );
}
