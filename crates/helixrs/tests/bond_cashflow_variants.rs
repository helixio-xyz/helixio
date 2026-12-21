//! Bonds whose cashflows differ from the bullet's, verified: the ex-dividend
//! rule on the fixed bond, the contractual accretion seam and the
//! payment-in-kind bond on its two bases, and the asset swap under both
//! conventions — each against the figures below at full precision.
//!
//! # The reference fixtures
//!
//! **Ex-dividend**: a ZAR bond on South African government conventions — 8.75%
//! semiannual ACT/ACT.ICMA, 2026-01-31 to 2044-01-31, a 10-calendar-day
//! ex-div rule — on a flat 9% curve from
//! 2026-07-20. Accrued per 100 at 07-19/20/21/22/27/30/31 and 08-01:
//! 4.0849448, 4.1091160, 4.1332873, −0.2175414, −0.0966851, −0.0241713, 0,
//! 0.0237772. Clean / accrued / dirty at 07-21: 95.9953662 / 4.1332873 /
//! 100.1286534; 07-22: 96.0055853 / −0.2175414 / 95.7880439; 07-27:
//! 96.0028966 / −0.0966851 / 95.9062116. All flows rebased to 07-27:
//! 100.2768986. A final-period bond maturing 07-31 is worth 99.9014185 dirty
//! at 07-27 — the discounted redemption alone.
//!
//! **PIK**: USD 10% semiannual 30/360,
//! 2026-01-15 to 2031-01-15, on a flat 8% curve. Accreted faces per 100:
//! 105.000000 / 110.250000 / 134.009564 (2029-01-15) / 162.889463 (maturity);
//! NPV 109.164143 per 100 — 1,091,641.4311 on 1,000,000 against the
//! cash-coupon twin's 1,074,104.9391; at 4% / 10% / 16%: 133.347998 /
//! 98.770389 / 73.158877. At 2029-01-15 the price is 138.805244 per 100 par
//! face and 103.578610 per 100 accreted face, ratio 1.340096.
//!
//! **Asset swap**: USD 5% annual 30/360 2026-01-01 to
//! 2031-01-01 on 1,000,000, curve from zero rates 3.0% (2031) / 3.2% (2037),
//! dirty at the T+2 settlement = clean + 0.02777778. Risk-free PV
//! **1,089,314.782022**; quarterly Act/360 annuity **4,692,295.262991**
//! (semiannual 4,674,689.6139, annual 4,639,610.9458). Par-par / proceeds
//! spreads: 90 → 402.866814 / 447.4917 bp; 98 → 232.374559 / 237.0497;
//! 104 → 104.505368 / 100.4591; 108.9037 → 0 / 0; 115 → −129.921483 /
//! −112.9479.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.
//! The asset-swap spreads are the exception the tests state: they were pinned
//! with the floating leg projected over its accrual period, the package projects
//! over the index's own window, and `WINDOW_SHIFT_BP` is the one shift between
//! the two.

use crate::common::d;
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::statics::securities::PriceBasis;
use helixrs::{
    AnyInstrument, AssetSwap, AssetSwapError, AssetSwapKind, Book, CallableBond, DayCountFraction,
    FixedRateBond, Frequency, PaymentInKindBond, Period, PeriodUnit, PiecewiseDiscount, PikError,
    Trade, YieldBasis, forward_price_with, yield_from_dirty_price,
};

use helixrs::instruments::bonds::curve_npv;

use helixrs::statics::conventions::DayType;

use helixrs::statics::securities::{BondStatic, CouponType, ExDivRule};

use helixrs::qad::FirstOrderForward;
use helixrs::statics::indices::registry as index_registry;
use helixrs::{
    AnyIndex, CollateralSpec, Curve, FixingStore, MarketContext, Priceable, PricingRiskFactors,
    YieldCurve,
};

fn ccy(code: &str) -> helixrs::Currency {
    code.parse().expect("a currency")
}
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

fn npv<P: Priceable<f64>>(p: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&p.risk_factors().expect("declares"))
        .expect("resolves");
    p.npv(&resolved).expect("prices")
}

// --- ex-dividend ------------------------------------------------------------------

fn ten_calendar_days() -> ExDivRule {
    ExDivRule {
        days: 10,
        day_type: DayType::Calendar,
    }
}

fn r2044() -> FixedRateBond {
    FixedRateBond::bullet(
        ccy("ZAR"),
        d(2026, 1, 31),
        d(2044, 1, 31),
        0.0875,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
    .with_ex_div(ten_calendar_days())
}

fn zar_curve() -> PiecewiseDiscount {
    zero_curve(d(2026, 7, 20), &[(d(2044, 1, 31), 0.090)])
}

/// The ex-div boundary and the negative accrual behind it.
#[test]
fn accrued_turns_negative_past_the_ex_div_date() {
    let b = r2044();
    assert_eq!(b.ex_div_date(d(2026, 7, 31)), Some(d(2026, 7, 21)));
    assert!(!b.is_ex_div(d(2026, 7, 21)), "on the date is still cum");
    assert!(b.is_ex_div(d(2026, 7, 22)));
    assert!(b.is_ex_div(d(2026, 7, 30)));
    assert!(
        !b.is_ex_div(d(2026, 7, 31)),
        "the coupon date starts a new period"
    );
    for (settlement, want) in [
        (d(2026, 7, 19), 4.084_944_8),
        (d(2026, 7, 20), 4.109_116_0),
        (d(2026, 7, 21), 4.133_287_3),
        (d(2026, 7, 22), -0.217_541_4),
        (d(2026, 7, 27), -0.096_685_1),
        (d(2026, 7, 30), -0.024_171_3),
        (d(2026, 7, 31), 0.0),
        (d(2026, 8, 1), 0.023_777_2),
    ] {
        let got = b.accrued(settlement);
        assert!((got - want).abs() < 5e-8, "{settlement}: {got} vs {want}");
    }
    // Reconstructed: 172 of 181 days, net of one full period.
    let by_hand = 4.375 * (172.0 / 181.0 - 1.0);
    assert!((b.accrued(d(2026, 7, 22)) - by_hand).abs() < 1e-12);
}

/// Dirty and clean across the boundary: the forgone coupon leaves the flows,
/// the redemption in a final period survives.
#[test]
fn the_ex_div_prices_tie_out() {
    let b = r2044();
    let curve = zar_curve();
    let v = curve.view::<f64>();
    for (settlement, clean, accrued, dirty) in [
        (d(2026, 7, 21), 95.995_366_2, 4.133_287_3, 100.128_653_4),
        (d(2026, 7, 22), 96.005_585_3, -0.217_541_4, 95.788_043_9),
        (d(2026, 7, 27), 96.002_896_6, -0.096_685_1, 95.906_211_6),
    ] {
        let got_dirty: f64 =
            forward_price_with(&b, settlement, &v, &v, PriceBasis::Dirty).expect("prices");
        let got_accrued = b.accrued(settlement);
        assert!(
            (got_dirty - dirty).abs() < 5e-8,
            "{settlement} dirty {got_dirty}"
        );
        assert!((got_accrued - accrued).abs() < 5e-8);
        assert!(
            (got_dirty - got_accrued - clean).abs() < 5e-8,
            "{settlement} clean"
        );
    }
    // Every flow after the (cum) valuation date, rebased to 07-27 — the
    // forgone coupon is the whole difference.
    let all: f64 = curve_npv(&b, &v, d(2026, 7, 20)).expect("npv");
    let rebased = all / v.discount(d(2026, 7, 27)).expect("df");
    assert!((rebased - 100.276_898_6).abs() < 5e-8, "{rebased}");
    let dirty_27: f64 =
        forward_price_with(&b, d(2026, 7, 27), &v, &v, PriceBasis::Dirty).expect("prices");
    let coupon =
        4.375 * v.discount(d(2026, 7, 31)).expect("df") / v.discount(d(2026, 7, 27)).expect("df");
    assert!((rebased - dirty_27 - coupon).abs() < 1e-9);
    // A final-period bond: the redemption survives, only the coupon drops.
    let final_period = FixedRateBond::bullet(
        ccy("ZAR"),
        d(2026, 1, 31),
        d(2026, 7, 31),
        0.0875,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
    .with_ex_div(ten_calendar_days());
    let got: f64 = forward_price_with(&final_period, d(2026, 7, 27), &v, &v, PriceBasis::Dirty)
        .expect("prices");
    assert!((got - 99.901_418_5).abs() < 5e-8, "{got}");
    let redemption_alone =
        100.0 * v.discount(d(2026, 7, 31)).expect("df") / v.discount(d(2026, 7, 27)).expect("df");
    assert!((got - redemption_alone).abs() < 1e-12);
    // Yield-space prices use the same flow set: the solved yield at the
    // ex-div dirty reproduces it.
    let basis = YieldBasis::compounded(b.frequency);
    let y = yield_from_dirty_price(&b, dirty_27, d(2026, 7, 27), basis).expect("a yield");
    let back: f64 = helixrs::instruments::bonds::dirty_price(&b, y, d(2026, 7, 27), basis);
    assert!((back - dirty_27).abs() < 1e-9);
}

/// The default is `ex_div = None`. A security can supply the rule directly
/// or through its calculation method. Business-day rules skip nonbusiness days.
#[test]
fn the_rule_is_absent_by_default_and_flows_in_from_the_static() {
    let plain = FixedRateBond::bullet(
        ccy("ZAR"),
        d(2026, 1, 31),
        d(2044, 1, 31),
        0.0875,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed");
    assert_eq!(plain.ex_div, None);
    assert!(!plain.is_ex_div(d(2026, 7, 27)));
    assert!((plain.accrued(d(2026, 7, 27)) - 4.375 * 177.0 / 181.0).abs() < 1e-12);

    let explicit = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "ZA0000000001".into(),
        currency: helixrs::Currency::ZAR,
        coupon_rate: 0.0875,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2026, 1, 31),
        maturity: d(2044, 1, 31),
    })
    .with_ex_div(ten_calendar_days());
    assert_eq!(
        FixedRateBond::from_static(&explicit).expect("built").ex_div,
        Some(ten_calendar_days())
    );
    let by_calc_type = BondStatic::new(helixrs::BondStaticTerms {
        instrument_id: "ZA0000000001".into(),
        currency: helixrs::Currency::ZAR,
        coupon_rate: 0.0875,
        coupon_type: CouponType::Fixed,
        day_count: DayCountFraction::ActActIcma,
        payment_frequency: Frequency::SemiAnnual,
        face_amount: 100.0,
        issue: d(2026, 1, 31),
        maturity: d(2044, 1, 31),
    })
    .with_calc_method(368);
    assert_eq!(
        FixedRateBond::from_static(&by_calc_type)
            .expect("built")
            .ex_div,
        Some(ten_calendar_days())
    );

    let gilt = FixedRateBond::bullet(
        ccy("GBP"),
        d(2026, 1, 7),
        d(2031, 1, 7),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
    .with_ex_div(ExDivRule {
        days: 7,
        day_type: DayType::Business,
    });
    // 2026-07-07 is a Tuesday: seven business days back is 2026-06-26.
    assert_eq!(gilt.ex_div_date(d(2026, 7, 7)), Some(d(2026, 6, 26)));
    assert!(gilt.is_ex_div(d(2026, 6, 29)));
    assert!(!gilt.is_ex_div(d(2026, 6, 26)));
}

// --- payment in kind ----------------------------------------------------------------

fn pik() -> PaymentInKindBond {
    PaymentInKindBond::new(
        ccy("USD"),
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.10,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )
    .expect("well formed")
}

fn pik_market(level: f64) -> MarketContext {
    MarketContext::new(d(2026, 1, 15)).with_discount(
        CollateralSpec::Currency(ccy("USD")),
        Arc::new(Curve::Piecewise(zero_curve(
            d(2026, 1, 15),
            &[(d(2031, 1, 15), level)],
        ))),
    )
}

/// The accretion factors compound per capitalisation and the events
/// reconstruct the redemption.
#[test]
fn accretion_compounds_per_capitalisation() {
    let b = pik();
    for (date, face) in [
        (d(2026, 1, 15), 100.0),
        (d(2026, 7, 14), 100.0),
        (d(2026, 7, 15), 105.0),
        (d(2027, 1, 15), 110.25),
        (d(2029, 1, 15), 134.009_564),
        (d(2031, 1, 15), 162.889_463),
    ] {
        assert!(
            (b.current_face(date) - face).abs() < 5e-7,
            "{date}: {}",
            b.current_face(date)
        );
    }
    assert!((b.accretion_factor(d(2031, 1, 15)) - 1.05_f64.powi(10)).abs() < 1e-12);
    let events = b.capitalisations();
    assert_eq!(events.len(), 10);
    assert!((events[0].amount() - 5.0).abs() < 1e-12);
    assert!((events[9].face_after - b.redemption_per_100()).abs() < 1e-12);
    assert_eq!(b.schedule().len(), 11);
}

/// The one flow, priced: the recorded NPV at 8%, the levels table, and the
/// distance from the cash-coupon twin.
#[test]
fn the_pik_npv_ties_out() {
    let b = pik();
    let per_100 = npv(&b, &pik_market(0.08));
    assert!((per_100 - 109.164_143).abs() < 5e-7, "{per_100}");
    let big = PaymentInKindBond::new(
        ccy("USD"),
        d(2026, 1, 15),
        d(2031, 1, 15),
        0.10,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        1_000_000.0,
    )
    .expect("well formed");
    let booked = npv(&big, &pik_market(0.08));
    assert!((booked - 1_091_641.431_1).abs() < 5e-5, "{booked}");
    let twin = CallableBond::new(big.bond.clone(), vec![]);
    let as_cash = npv(&twin, &pik_market(0.08));
    assert!((as_cash - 1_074_104.939_1).abs() < 5e-5, "{as_cash}");
    assert!((booked - as_cash - 17_536.492_0).abs() < 1e-4);
    for (level, want) in [(0.04, 133.347_998), (0.10, 98.770_389), (0.16, 73.158_877)] {
        let got = npv(&b, &pik_market(level));
        assert!((got - want).abs() < 5e-7, "{level}: {got}");
    }
}

/// The two bases at a settlement, convertible by the ratio, with the yields
/// inverting the prices exactly.
#[test]
fn the_two_bases_convert_by_the_ratio() {
    let b = pik();
    let settle = d(2029, 1, 15);
    assert!((b.accretion_factor(settle) - 1.340_096).abs() < 5e-7);
    // The fixture's curve is continuously compounded at 8%, and 30/360 measures
    // exactly two years to maturity, so the yield-space price at 8%
    // continuous is the recorded curve forward.
    let continuous = YieldBasis::continuous();
    let on_par = b.dirty_price_on_par_face(0.08, settle, continuous);
    let on_accreted = b.dirty_price_on_accreted_face(0.08, settle, continuous);
    assert!((on_par - 138.805_244).abs() < 5e-7, "{on_par}");
    assert!((on_accreted - 103.578_610).abs() < 5e-7, "{on_accreted}");
    assert!((b.to_accreted_basis(on_par, settle) - on_accreted).abs() < 1e-12);
    assert!((b.to_par_basis(on_accreted, settle) - on_par).abs() < 1e-12);
    // On a capitalisation date nothing has accrued on either basis.
    assert_eq!(b.accrued_on_accreted_face(settle), 0.0);
    // Between capitalisations the par-basis accrued is the accreted-basis
    // accrued grown by the ratio.
    let mid = d(2029, 4, 15);
    assert!((b.accrued_on_accreted_face(mid) - 2.5).abs() < 1e-12);
    assert!((b.accrued_on_par_face(mid) - 2.5 * b.accretion_factor(mid)).abs() < 1e-12);
    // Clean = dirty − accrued on each basis.
    for comp in [
        YieldBasis::compounded(b.bond.frequency),
        YieldBasis::continuous(),
        YieldBasis::simple(),
    ] {
        let dp = b.dirty_price_on_par_face(0.07, mid, comp);
        assert!(
            (b.clean_price_on_par_face(0.07, mid, comp) - (dp - b.accrued_on_par_face(mid))).abs()
                < 1e-12
        );
        let da = b.dirty_price_on_accreted_face(0.07, mid, comp);
        assert!(
            (b.clean_price_on_accreted_face(0.07, mid, comp)
                - (da - b.accrued_on_accreted_face(mid)))
            .abs()
                < 1e-12
        );
        // The yields invert the prices in closed form.
        assert!(
            (b.yield_from_par_face(dp, mid, comp) - 0.07).abs() < 1e-13,
            "{comp:?}"
        );
        assert!(
            (b.yield_from_accreted_face(da, mid, comp) - 0.07).abs() < 1e-13,
            "{comp:?}"
        );
    }
    assert_eq!(
        PaymentInKindBond::new(
            ccy("USD"),
            d(2026, 1, 15),
            d(2031, 1, 15),
            0.0,
            Frequency::SemiAnnual,
            DayCountFraction::Thirty360,
            100.0
        )
        .err(),
        Some(PikError::NonPositiveRate)
    );
}

// --- asset swap -----------------------------------------------------------------

const ASW_FACE: f64 = 1_000_000.0;
const ASW_INDEX: &str = "USD-SOFR-TERM-3M";

/// How far every recorded spread sits from the package's, whose leg projects
/// over the index's own window, as every term leg does. The recorded figures
/// are on the accrual. On one curve the index part does not telescope on the
/// periods whose boundaries roll, and that term over the annuity lowers every
/// spread by the same amount whatever the price, par-par and proceeds alike.
/// A move that varied with the price would be something else. The package is
/// on Term SOFR 3M, fixing on the government-securities calendar.
const WINDOW_SHIFT_BP: f64 = 0.023_346;

fn corp() -> CallableBond {
    CallableBond::new(
        FixedRateBond::bullet(
            ccy("USD"),
            d(2026, 1, 1),
            d(2031, 1, 1),
            0.05,
            Frequency::Annual,
            DayCountFraction::Thirty360,
            ASW_FACE,
        )
        .expect("well formed"),
        vec![],
    )
}

/// The fixture's one curve, discounting and projecting both.
fn asw_market() -> MarketContext {
    asw_market_on(d(2026, 1, 1), 0.0)
}

/// The fixture's curve as of `as_of`, projecting `basis` below where it
/// discounts. A zero basis is the single-curve market.
///
/// A package starting on `as_of` fixed its first period on the index's lag,
/// two business days before, so that print is published: the rate the
/// projection curve implies over the index's own window from `as_of`, which is
/// what the period would have projected. The recorded fixture states no
/// fixing, so it is derived here.
fn asw_market_on(as_of: Date, basis: f64) -> MarketContext {
    let piecewise = |shift: f64| {
        zero_curve(
            as_of,
            &[
                (d(2031, 1, 1), 0.030 + shift),
                (d(2037, 1, 1), 0.032 + shift),
            ],
        )
    };
    let discount = Arc::new(Curve::Piecewise(piecewise(0.0)));
    let projected = piecewise(-basis);
    let projection = if basis == 0.0 {
        Arc::clone(&discount)
    } else {
        Arc::new(Curve::Piecewise(projected.clone()))
    };
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(ASW_INDEX) else {
        panic!("{ASW_INDEX} is a registered term index")
    };
    let first: f64 = index
        .forecast(&projected.view::<f64>(), as_of)
        .expect("a window");
    MarketContext::new(as_of)
        .with_discount(CollateralSpec::Currency(ccy("USD")), discount)
        .with_projection(ASW_INDEX, projection)
        .with_fixings(
            FixingStore::from_observations(&[(ASW_INDEX, index.fixing_date(as_of), first)])
                .expect("well formed"),
        )
}

/// The fixture's dirty price from a clean quote: T+2 settlement accrual.
fn dirty(clean: f64) -> f64 {
    clean + corp().bond.accrued(d(2026, 1, 3))
}

/// The fixture's package: settling on the bond's issue, which is also the
/// valuation date.
fn quarterly(clean: f64, spread: f64) -> AssetSwap {
    AssetSwap::new(
        corp(),
        d(2026, 1, 1),
        ASW_INDEX,
        Period::new(3, PeriodUnit::Month),
        ASW_FACE,
        dirty(clean),
        spread,
    )
    .expect("well formed")
}

fn resolved_spread(a: &AssetSwap, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&a.risk_factors().expect("declares"))
        .expect("resolves");
    a.par_asset_swap_spread(&resolved).expect("a spread")
}

/// The numerator and denominator the spread is built from.
#[test]
fn the_bond_value_and_the_annuity_tie_out() {
    let m = asw_market();
    let a = quarterly(98.0, 0.0);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&a.risk_factors().expect("declares"))
        .expect("resolves");
    assert!((corp().bond.accrued(d(2026, 1, 3)) - 0.027_777_78).abs() < 5e-9);
    let pv: f64 = a.bond_value(&resolved).expect("pv");
    assert!(rel(pv, 1_089_314.782_022) < 1e-10, "{pv}");
    let annuity: f64 = a.annuity(&resolved, ASW_FACE).expect("annuity");
    assert!(rel(annuity, 4_692_295.262_991) < 1e-10, "{annuity}");
    assert_eq!(a.float_schedule.len(), 21);
    for (months, want) in [(6, 4_674_689.613_9), (12, 4_639_610.945_8)] {
        let other = AssetSwap::new(
            corp(),
            d(2026, 1, 1),
            ASW_INDEX,
            Period::new(months, PeriodUnit::Month),
            ASW_FACE,
            dirty(98.0),
            0.0,
        )
        .expect("well formed");
        let got: f64 = other.annuity(&resolved, ASW_FACE).expect("annuity");
        assert!(rel(got, want) < 1e-9, "{months}m: {got}");
    }
    // The annuity scales linearly with its notional.
    let half: f64 = a.annuity(&resolved, ASW_FACE / 2.0).expect("annuity");
    assert!((half * 2.0 - annuity).abs() < 1e-6);
}

/// Par-par and proceeds spreads along the fixture's price ladder, and the
/// package at its par spread is worth nothing.
#[test]
fn the_par_spreads_tie_out_under_both_conventions() {
    let m = asw_market();
    // The recorded figures, less the one shift `WINDOW_SHIFT_BP` explains.
    for (clean, par_par_bp, proceeds_bp) in [
        (90.0, 402.866_814, 447.4917),
        (98.0, 232.374_559, 237.0497),
        (104.0, 104.505_368, 100.4591),
        (108.9037, 0.0, 0.0),
        (115.0, -129.921_483, -112.9479),
    ] {
        let pp = resolved_spread(&quarterly(clean, 0.0), &m) * 1e4;
        let pr = resolved_spread(
            &quarterly(clean, 0.0).with_kind(AssetSwapKind::Proceeds),
            &m,
        ) * 1e4;
        let (par_par_bp, proceeds_bp) =
            (par_par_bp - WINDOW_SHIFT_BP, proceeds_bp - WINDOW_SHIFT_BP);
        assert!((pp - par_par_bp).abs() < 5e-5, "{clean}: par-par {pp}");
        assert!((pr - proceeds_bp).abs() < 5e-5, "{clean}: proceeds {pr}");
        // s_proceeds = (s_par + k) / P_dirty − k, with k = I / A the index
        // part per unit of annuity: I scales with the floating notional under
        // proceeds while the bond and the proceeds do not. It was
        // s_par / P_dirty while the one-curve index part telescoped to zero.
        if clean != 108.9037 {
            let k = index_part_per_annuity(&quarterly(clean, 0.0), &m) * 1e4;
            assert!(rel(pr, (pp + k) / (dirty(clean) / 100.0) - k) < 1e-12);
        }
        // At the par spread the package is worth nothing; away from it the
        // value is linear in the spread with slope ±annuity.
        let at_par = quarterly(clean, pp / 1e4);
        assert!(npv(&at_par, &m).abs() < 1e-6, "{clean}");
        let above = quarterly(clean, pp / 1e4 + 0.0001);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&above.risk_factors().expect("declares"))
            .expect("resolves");
        let annuity: f64 = above.annuity(&resolved, ASW_FACE).expect("annuity");
        assert!((npv(&above, &m) - annuity * 0.0001).abs() < 1e-6);
        // The seller is the mirror image.
        let sold = quarterly(clean, pp / 1e4 + 0.0001).with_position(helixrs::Position::Short);
        assert!((npv(&sold, &m) + npv(&above, &m)).abs() < 1e-9);
    }
}

/// On one curve with nothing fixed, the floating leg's index part and its
/// notional exchanges telescope away **where every period is its index's
/// window**. The package is then the closed form
/// `s·A − PV_bond + P_dirty·N`, read off a real IBOR leg rather than assumed.
/// The schedule here is built that way: each date the index maturity of the
/// one before.
#[test]
fn on_one_curve_the_index_part_vanishes_where_the_windows_coincide() {
    let m = asw_market();
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(ASW_INDEX) else {
        panic!("{ASW_INDEX} is a registered term index")
    };
    let mut windows = vec![d(2026, 1, 1)];
    while *windows.last().expect("dates") < d(2030, 10, 1) {
        let next = index.maturity_date(*windows.last().expect("dates"));
        windows.push(next);
    }
    for kind in [AssetSwapKind::ParPar, AssetSwapKind::Proceeds] {
        let a = AssetSwap::from_schedule(
            corp(),
            ASW_INDEX,
            windows.clone(),
            DayCountFraction::Act360,
            ASW_FACE,
            dirty(98.0),
            0.0125,
        )
        .expect("well formed")
        .with_kind(kind);
        let (got, closed) = package_and_closed_form(&a, &m);
        assert!(
            (got - closed).abs() < 1e-7,
            "{kind:?}: {got} against {closed}"
        );
    }
}

/// The package leg is the note's leg: a regular period projects over the
/// index's window, not over its accrual. On the fixture's schedule some
/// accruals end a few days off their index maturity (the first runs from New
/// Year's Day, a holiday), so those coupons read the index window and the
/// one-curve index part is not exactly zero — about 0.03bp of spread.
/// The window anchors on the fixing's **value date**: for the New Year's Day
/// start that is the 2nd, the raw boundary everywhere it is a business day.
#[test]
fn the_package_leg_projects_over_the_index_window() {
    let m = asw_market();
    let Some(AnyIndex::Ibor(index)) = index_registry::lookup(ASW_INDEX) else {
        panic!("{ASW_INDEX} is a registered term index")
    };
    let a = quarterly(98.0, 0.0125);
    let mut parted = 0;
    for coupon in a.floating.coupons() {
        let helixrs::AnyCoupon::Ibor(c) = coupon else {
            panic!("an IBOR leg")
        };
        let window = c.fixing_window.expect("a regular period");
        assert_eq!(window.start, index.value_date(c.accrual_start));
        assert_eq!(window.end, index.maturity_date(window.start));
        assert_eq!(c.fixing_date, Some(index.fixing_date(c.accrual_start)));
        if window.end != c.accrual_end {
            parted += 1;
        }
    }
    assert!(parted > 0, "no period parts from its index window here");
    let (got, closed) = package_and_closed_form(&a, &m);
    assert!(
        (got - closed).abs() > 1.0,
        "the index part telescoped although {parted} periods part from their windows"
    );
}

/// The floating leg's index part `I` over the annuity `A`, both on the
/// package's floating notional: the value the closed form leaves out, per
/// unit of spread.
fn index_part_per_annuity(a: &AssetSwap, m: &MarketContext) -> f64 {
    let (got, closed) = package_and_closed_form(a, m);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&a.risk_factors().expect("declares"))
        .expect("resolves");
    let annuity: f64 = a.annuity(&resolved, a.annuity_notional()).expect("annuity");
    (got - closed) / annuity
}

/// The package's value, and the closed form on the same market.
fn package_and_closed_form(a: &AssetSwap, m: &MarketContext) -> (f64, f64) {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&a.risk_factors().expect("declares"))
        .expect("resolves");
    let annuity: f64 = a.annuity(&resolved, a.annuity_notional()).expect("annuity");
    let bond: f64 = a.bond_value(&resolved).expect("pv");
    (npv(a, m), annuity * a.spread - bond + a.proceeds())
}

/// A package on a bond already in issue starts when it settles. Its floating
/// leg's first period runs from the start to the next roll, and the annuity
/// counts nothing before it. A leg running from the bond's issue would pay
/// the first period's spread over months before the trade.
#[test]
fn a_seasoned_package_accrues_its_spread_from_the_start() {
    let start = d(2027, 3, 15);
    let m = asw_market_on(start, 0.0);
    let a = AssetSwap::new(
        corp(),
        start,
        ASW_INDEX,
        Period::new(3, PeriodUnit::Month),
        ASW_FACE,
        dirty(98.0),
        0.0,
    )
    .expect("well formed");
    assert_eq!(a.start, start);
    assert_eq!(a.float_schedule[0], start);
    assert_eq!(
        a.float_schedule[1],
        d(2027, 4, 1),
        "the stub ends on a roll"
    );
    assert_eq!(*a.float_schedule.last().expect("dates"), d(2031, 1, 1));

    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&a.risk_factors().expect("declares"))
        .expect("resolves");
    let by_hand: f64 = a
        .float_schedule
        .windows(2)
        .map(|w| {
            DayCountFraction::Act360.year_fraction(w[0], w[1])
                * resolved.disc.discount(w[1]).expect("df")
        })
        .sum::<f64>()
        * ASW_FACE;
    let annuity: f64 = a.annuity(&resolved, ASW_FACE).expect("annuity");
    assert!(rel(annuity, by_hand) < 1e-12, "{annuity} against {by_hand}");
    // 17 days of stub, not the 73 since the period's roll.
    let first = DayCountFraction::Act360.year_fraction(a.float_schedule[0], a.float_schedule[1]);
    assert!((first - 17.0 / 360.0).abs() < 1e-15);
    // Priced at its own par spread the package is still worth nothing.
    let s = resolved_spread(&a, &m);
    let at_par = AssetSwap { spread: s, ..a };
    assert!(npv(&at_par, &m).abs() < 1e-6);
}

/// Projected below where it discounts, the index pays less than the discount
/// curve's forwards. The spread makes up the difference, so the par spread
/// rises by about the basis, and the package now carries risk to the
/// projection curve, which a single-curve formula could not see.
#[test]
fn a_basis_between_projection_and_discount_lands_in_the_spread() {
    let one = resolved_spread(&quarterly(98.0, 0.0), &asw_market());
    let basis = 0.0050;
    let two = resolved_spread(&quarterly(98.0, 0.0), &asw_market_on(d(2026, 1, 1), basis));
    let lift = (two - one) * 1e4;
    // Not an exact 50: the shift is continuous on Act/365F and the spread
    // accrues simply on Act/360, which scales it by about 360/365 before
    // quarterly compounding adds a little back. 49.66bp measured.
    assert!((49.3..50.0).contains(&lift), "the spread rose by {lift}bp");
    // A package struck at the one-curve par spread is out of the money against
    // the basis by the lift times the annuity.
    let struck = quarterly(98.0, one);
    let m = asw_market_on(d(2026, 1, 1), basis);
    assert!(npv(&struck, &m) < -ASW_FACE * 0.004 * 4.0);
}

/// Booked, mode-identical, and validated at construction.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one table of variants, each booked and checked the same way; \
              splitting it would hide which variants are covered"
)]
fn the_variants_are_bookable_mode_identical_and_validated() {
    let m = asw_market().with_discount(
        CollateralSpec::Currency(ccy("USD")),
        Arc::new(Curve::Piecewise(zero_curve(
            d(2026, 1, 1),
            &[(d(2031, 1, 1), 0.030), (d(2037, 1, 1), 0.032)],
        ))),
    );
    let pik_bond = PaymentInKindBond::new(
        ccy("USD"),
        d(2026, 1, 1),
        d(2031, 1, 1),
        0.10,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        1_000_000.0,
    )
    .expect("well formed");
    let asw = quarterly(98.0, 0.02);
    for instrument in [
        AnyInstrument::PaymentInKindBond(Box::new(pik_bond.clone())),
        AnyInstrument::AssetSwap(Box::new(asw.clone())),
    ] {
        let passive = npv(&instrument, &m);
        let lifted = m.lift::<FirstOrderForward<f64>>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&instrument.risk_factors().expect("declares"))
            .expect("resolves");
        let forward_value =
            <AnyInstrument as Priceable<FirstOrderForward<f64>>>::npv(&instrument, &resolved)
                .expect("prices");
        assert_eq!(passive.to_bits(), forward_value.value().to_bits());
        let book = Book::new().with(Trade::new("T", instrument, 1.0));
        let (active, risk) = book.risk_on(&m).expect("risks");
        assert_eq!(passive.to_bits(), active.to_bits());
        assert!(!risk.is_empty());
    }
    let callable = CallableBond::new(
        corp().bond,
        vec![helixrs::instruments::bonds::Callability::call(
            d(2029, 1, 1),
            100.0,
        )],
    );
    assert_eq!(
        AssetSwap::new(
            callable,
            d(2026, 1, 1),
            ASW_INDEX,
            Period::new(3, PeriodUnit::Month),
            ASW_FACE,
            98.0,
            0.0
        )
        .err(),
        Some(AssetSwapError::CallableUnderlying)
    );
    assert_eq!(
        AssetSwap::new(
            corp().issued_by("ACME/SeniorUnSec/XR14/USD".parse().unwrap()),
            d(2026, 1, 1),
            ASW_INDEX,
            Period::new(3, PeriodUnit::Month),
            ASW_FACE,
            98.0,
            0.0
        )
        .err(),
        Some(AssetSwapError::CreditTaggedUnderlying)
    );
    assert_eq!(
        AssetSwap::from_schedule(
            corp(),
            ASW_INDEX,
            vec![d(2027, 1, 1), d(2026, 1, 1)],
            DayCountFraction::Act360,
            ASW_FACE,
            98.0,
            0.0
        )
        .err(),
        Some(AssetSwapError::FloatScheduleNotAscending)
    );
    assert_eq!(
        AssetSwap::from_schedule(
            corp(),
            ASW_INDEX,
            vec![d(2026, 1, 1)],
            DayCountFraction::Act360,
            ASW_FACE,
            98.0,
            0.0
        )
        .err(),
        Some(AssetSwapError::FloatScheduleTooShort)
    );
    assert_eq!(
        AssetSwap::new(
            corp(),
            d(2026, 1, 1),
            ASW_INDEX,
            Period::new(3, PeriodUnit::Month),
            0.0,
            98.0,
            0.0
        )
        .err(),
        Some(AssetSwapError::NonPositiveNotional)
    );
    assert_eq!(
        AssetSwap::new(
            corp(),
            d(2026, 1, 1),
            ASW_INDEX,
            Period::new(3, PeriodUnit::Month),
            ASW_FACE,
            f64::NAN,
            0.0
        )
        .err(),
        Some(AssetSwapError::NonFiniteTerms)
    );
    // A package cannot start once the bond has matured.
    assert_eq!(
        AssetSwap::new(
            corp(),
            d(2031, 1, 1),
            ASW_INDEX,
            Period::new(3, PeriodUnit::Month),
            ASW_FACE,
            98.0,
            0.0
        )
        .err(),
        Some(AssetSwapError::FloatScheduleTooShort)
    );
}

/// The accretion readings over an instrument are the PIK bond's own.
#[test]
fn the_bare_accretion_verbs_read_as_the_bonds_own() {
    let bond = pik();
    let instrument = AnyInstrument::PaymentInKindBond(Box::new(bond.clone()));
    let table = helixrs::pik_capitalisations(&instrument).expect("a PIK bond");
    let rows = bond.capitalisations();
    assert_eq!(table.len(), rows.len());
    assert_eq!(
        table.columns().collect::<Vec<_>>(),
        [
            "date",
            "rate",
            "year_fraction",
            "face_before",
            "face_after",
            "amount"
        ]
    );
    assert_eq!(
        table["face_after"].numbers().unwrap()[0],
        rows[0].face_after
    );
    assert_eq!(table["amount"].numbers().unwrap()[0], rows[0].amount());
    let date = d(2028, 3, 1);
    assert_eq!(
        helixrs::pik_accreted_face(&instrument, date).expect("a PIK bond"),
        bond.current_face(date)
    );
    assert_eq!(
        helixrs::pik_accreted_redemption(&instrument).expect("a PIK bond"),
        bond.redemption_per_100()
    );
}

/// The spot flow selection at `t` rebased to `t`: what a buyer settling at
/// `t` is owed, valued on the curve.
fn spot_selection_at(b: &FixedRateBond, t: Date, v: &impl YieldCurve<f64>) -> f64 {
    let pv: f64 = b
        .dated_flows_per_100(t)
        .iter()
        .map(|(date, amount)| amount * v.discount(*date).expect("df"))
        .sum();
    pv / v.discount(t).expect("df")
}

/// Inside the window the forward drops an amortiser's coupon and keeps its
/// paydown, as the spot does.
#[test]
fn an_amortisers_paydown_survives_the_forward_window() {
    let b = FixedRateBond::bullet(
        ccy("ZAR"),
        d(2026, 1, 31),
        d(2027, 1, 31),
        0.0875,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
    .with_amortisation(vec![1.0, 0.5])
    .expect("a valid profile")
    .with_ex_div(ten_calendar_days());
    let curve = zar_curve();
    let v = curve.view::<f64>();
    let t = d(2026, 7, 27);
    assert_eq!(b.dated_flows_per_100(t)[0], (d(2026, 7, 31), 50.0));
    let got: f64 = forward_price_with(&b, t, &v, &v, PriceBasis::Dirty).expect("prices");
    assert!((got - spot_selection_at(&b, t, &v)).abs() < 1e-12, "{got}");
}

/// A coupon whose payment a calendar rolls is still the one forgone.
#[test]
fn a_rolled_coupon_is_still_forgone_forward() {
    use helixrs::statics::calendars::lookup;
    use helixrs::statics::conventions::BusinessDayConvention;

    let cum = FixedRateBond::bullet(
        ccy("ZAR"),
        d(2026, 4, 30),
        d(2027, 10, 31),
        0.0875,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
    .with_payment_calendar(
        lookup("ZAJO").expect("a calendar"),
        BusinessDayConvention::Following,
    );
    let ex = cum.clone().with_ex_div(ten_calendar_days());
    // Saturday 31 October 2026 pays on Monday 2 November.
    let curve = zero_curve(d(2026, 10, 20), &[(d(2027, 10, 31), 0.09)]);
    let v = curve.view::<f64>();
    let t = d(2026, 10, 26);
    assert!(ex.is_ex_div(t));
    let got: f64 = forward_price_with(&ex, t, &v, &v, PriceBasis::Dirty).expect("prices");
    let with_coupon: f64 = forward_price_with(&cum, t, &v, &v, PriceBasis::Dirty).expect("prices");
    let (paid, coupon) = cum.dated_flows_per_100(t)[0];
    assert_eq!(paid, d(2026, 11, 2));
    let rebased = coupon * v.discount(paid).expect("df") / v.discount(t).expect("df");
    assert!(
        (with_coupon - got - rebased).abs() < 1e-12,
        "{got} vs {with_coupon}"
    );
    assert!((got - spot_selection_at(&ex, t, &v)).abs() < 1e-12);
}
