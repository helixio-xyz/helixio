//! Swaptions, verified: the rate vol surface as a lifted store with vega on
//! its own axis, the seam's surface declaration, the two European engines,
//! parity, the Bermudan on the lattice, cross-mode identity, and the reference
//! tie-outs.
//!
//! # The reference fixture
//!
//! Figures recorded at full precision: valuation
//! 2026-01-01, a USD SOFR curve from zero rates 2.80% / 3.10% / 3.30% / 3.40%
//! at 2027 / 2031 / 2036 / 2041 (log-linear), a normal swaption surface over
//! expiries 1/2/3/5y × tenors 2/5/10y, and the `1y5y` payer on 10,000,000
//! struck at 3.00%: expiry **2027-01-05** (spot plus one year), underlying
//! 2027-01-05 to 2032-01-05. Recorded: forward swap rate **0.032443858235570**,
//! annuity **44,830,315.6991906613**, present value **240,093.0680736253**
//! (normal) and **109,558.9362246520** (the same 1.00% read as lognormal),
//! **180,033.9446436737** struck at the forward, VEGA **174,597.7172920401**
//! per vol point, and the four non-zero node vegas per unit vol: `1y×5y`
//! 17,053,395.4565300755, `1y×10y` 9,349.4492634488, `2y×5y`
//! 396,809.2744661511, `2y×10y` 217.5489443345. The interpolated vol at the
//! query `(1.010958904, 5.002739726)` is 0.010011652875832.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::DayCountFraction;
use jiff::civil::Date;

use helixrs::market::risk::axis_of;

use helixrs::statics::conventions::Side;

use helixrs::qad::FirstOrderForward;
use helixrs::{
    AnyInstrument, BermudanSwaption, Book, CollateralSpec, Curve, EuropeanSwaption, HullWhite,
    MarketContext, MarketInputId, PiecewiseDiscount, Priceable, PricingError, PricingRiskFactors,
    RateVolSurface, RiskAxis, SwaptionEngine, SwaptionError, SwaptionSettlement,
    SwaptionUnderlying, Trade, VolConvention, YieldCurve, hull_white_mean_reversion_label,
    hull_white_sigma_label, payer_swaption, swap_builder_on_index,
};

const NOTIONAL: f64 = 10_000_000.0;
const STRIKE: f64 = 0.030;
const A: f64 = 0.03;
const SIGMA: f64 = 0.010_780_951_457;

fn valuation() -> Date {
    d(2026, 1, 1)
}
fn expiry() -> Date {
    d(2027, 1, 5)
}
fn termination() -> Date {
    d(2032, 1, 5)
}

/// The fixture's curve: zero rates on Act/365F, log-linear between pillars.
fn curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (d(2027, 1, 1), 0.0280),
        (d(2031, 1, 1), 0.0310),
        (d(2036, 1, 1), 0.0330),
        (d(2041, 1, 1), 0.0340),
    ]
    .into_iter()
    .map(|(date, z)| {
        let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
        (date, (-z * t).exp())
    })
    .collect();
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("curve"),
    )
}

fn surface(convention: VolConvention) -> RateVolSurface {
    RateVolSurface::new(
        vec![1.0, 2.0, 3.0, 5.0],
        vec![2.0, 5.0, 10.0],
        &[
            vec![0.0090, 0.0100, 0.0110],
            vec![0.0095, 0.0105, 0.0115],
            vec![0.0100, 0.0110, 0.0120],
            vec![0.0105, 0.0115, 0.0125],
        ],
        convention,
    )
    .expect("well formed")
}

fn bare_market() -> MarketContext {
    let c = Arc::new(curve());
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::clone(&c))
        .with_projection("USD-SOFR", c)
        .with_pinned_input(hull_white_mean_reversion_label(usd()), A)
        .with_pinned_input(hull_white_sigma_label(usd()), SIGMA)
}

fn market_with(convention: VolConvention) -> MarketContext {
    bare_market().with_swaption_vols(usd(), surface(convention))
}

fn market() -> MarketContext {
    market_with(VolConvention::Normal)
}

/// The underlying: a plain forward-starting SOFR OIS from the template.
fn underlying(rate: f64) -> SwaptionUnderlying {
    let built = swap_builder_on_index(expiry(), termination(), "USD-SOFR")
        .expect("a registered index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(rate)
        .with_side(helixrs::Side::Payer)
        .build()
        .expect("well specified");
    match built {
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s),
        other => panic!("expected an OIS, got {}", other.product_name()),
    }
}

fn swaption(strike: f64, kind: Side) -> EuropeanSwaption {
    EuropeanSwaption::new(underlying(strike), expiry(), strike, kind).expect("well formed")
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

fn rel(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs().max(1e-300)
}

// --- the surface as a store ---------------------------------------------------

/// The surface's nodes are lifted on their own axis, in row-major order,
/// under exactly comparable keys.
#[test]
fn the_surface_lifts_on_the_rate_vol_axis() {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let ids: Vec<MarketInputId> = view
        .input_ids()
        .into_iter()
        .filter(|id| matches!(id, MarketInputId::RateVolNode { .. }))
        .collect();
    assert_eq!(ids.len(), 12);
    let MarketInputId::RateVolNode {
        currency,
        expiry_bp,
        tenor_bp,
        spread_bp: None,
    } = &ids[4]
    else {
        panic!("a rate vol node")
    };
    assert_eq!(*currency, usd());
    assert_eq!((*expiry_bp, *tenor_bp), (20_000, 50_000));
    for id in &ids {
        assert_eq!(axis_of(id), Some(RiskAxis::RateVol));
    }
}

/// Declaring the surface for a currency the market has none for is a typed
/// failure naming the currency, and a book of swaps never lifts one.
#[test]
fn a_missing_surface_is_a_typed_failure_and_an_unrequested_one_is_untouched() {
    let sw = swaption(STRIKE, Side::Payer);
    let err = npv_result(&sw, &bare_market()).expect_err("no surface");
    assert_eq!(err, PricingError::MissingSwaptionVols { currency: usd() });
    // A swap alone lifts no surface: the risk vector has no rate vol axis.
    let AnyInstrument::Ois(ois) = swap_builder_on_index(expiry(), termination(), "USD-SOFR")
        .expect("index")
        .with_notional(NOTIONAL)
        .with_fixed_rate(STRIKE)
        .build()
        .expect("swap")
    else {
        panic!("an OIS")
    };
    let book = Book::new().with(Trade::new("S", AnyInstrument::Ois(ois), 1.0));
    let (_, risk) = book.risk_on(&market()).expect("risks");
    assert!(!risk.axes().contains(&RiskAxis::RateVol));
}

// --- the reference fixture ----------------------------------------------------

/// The underlying's curve quantities: the forward swap rate and the annuity
/// the whole formula hangs off.
#[test]
fn the_underlying_reproduces_the_forward_and_the_annuity() {
    let m = market();
    let sw = swaption(STRIKE, Side::Payer);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&sw.risk_factors().expect("declares"))
        .expect("resolves");
    let forward = sw.par_rate(&resolved).expect("forward");
    assert!(
        rel(forward, 0.032_443_858_235_570) < 1e-12,
        "forward {forward:.15}"
    );
    let annuity = sw
        .underlying
        .fixed()
        .bpv(&resolved.disc)
        .expect("bpv")
        .abs()
        / 1e-4;
    assert!(
        rel(annuity, 44_830_315.699_190_66) < 1e-12,
        "annuity {annuity:.10}"
    );
    assert_eq!(sw.underlying.effective_date(), Some(expiry()));
    assert_eq!(sw.underlying.termination_date(), Some(termination()));
}

/// The recorded present values: normal, the same quotes read as lognormal,
/// struck at the forward, and a strike ladder.
#[test]
fn the_present_values_tie_out() {
    let normal = npv(&swaption(STRIKE, Side::Payer), &market());
    assert!(
        rel(normal, 240_093.068_073_625_3) < 1e-10,
        "normal {normal:.10}"
    );
    let lognormal = npv(
        &swaption(STRIKE, Side::Payer),
        &market_with(VolConvention::Lognormal),
    );
    assert!(
        rel(lognormal, 109_558.936_224_652) < 1e-10,
        "lognormal {lognormal:.10}"
    );
    let atm = npv(&swaption(0.032_443_858_235_570, Side::Payer), &market());
    assert!(rel(atm, 180_033.944_643_673_7) < 1e-10, "atm {atm:.10}");
    for (strike, want) in [
        (0.020, 581_357.549_520_658),
        (0.028, 296_907.117_492_664_4),
        (0.034, 147_299.692_024_682_7),
        (0.042, 41_370.060_060_821_9),
    ] {
        let got = npv(&swaption(strike, Side::Payer), &market());
        assert!(
            rel(got, want) < 1e-10,
            "strike {strike}: {got:.10} vs {want}"
        );
    }
}

/// Vega off the ordinary risk pass: the four nodes the read touched, and
/// their sum — the recorded VEGA per vol point is the node sum per unit vol
/// over one hundred.
#[test]
fn vega_lands_on_the_surface_nodes_it_read() {
    let book = Book::new().with(Trade::new(
        "SW1",
        AnyInstrument::EuropeanSwaption(Box::new(swaption(STRIKE, Side::Payer))),
        1.0,
    ));
    let (value, risk) = book.risk_on(&market()).expect("values and risks");
    assert!(rel(value, 240_093.068_073_625_3) < 1e-10);
    let nodes: Vec<(u32, u32, f64)> = risk
        .on_axis(RiskAxis::RateVol)
        .into_iter()
        .map(|e| match &e.id {
            MarketInputId::RateVolNode {
                expiry_bp,
                tenor_bp,
                ..
            } => (*expiry_bp, *tenor_bp, e.value),
            other => panic!("{other} on the rate vol axis"),
        })
        .collect();
    let expected = [
        (10_000, 50_000, 17_053_395.456_530_08),
        (10_000, 100_000, 9_349.449_263_448_8),
        (20_000, 50_000, 396_809.274_466_151_1),
        (20_000, 100_000, 217.548_944_334_5),
    ];
    assert_eq!(nodes.len(), 4, "{nodes:?}");
    for (e, t, want) in expected {
        let got = nodes
            .iter()
            .find(|(ne, nt, _)| (*ne, *nt) == (e, t))
            .map_or_else(|| panic!("node {e}x{t} missing"), |(_, _, v)| *v);
        assert!(rel(got, want) < 1e-8, "node {e}x{t}: {got:.10} vs {want}");
    }
    let vega_per_point = risk.total_on(RiskAxis::RateVol) / 100.0;
    assert!(
        rel(vega_per_point, 174_597.717_292_040_1) < 1e-8,
        "vega {vega_per_point:.10}"
    );
}

// --- the engines and their invariants -----------------------------------------

/// The forward swap's value at the strike off its own legs, `A·(F − K)`.
fn forward_swap(payer: &EuropeanSwaption, resolved: &helixrs::PricingView<'_, f64>) -> (f64, f64) {
    let forward = payer.par_rate(resolved).expect("forward");
    let annuity = payer
        .underlying
        .fixed()
        .bpv(&resolved.disc)
        .expect("bpv")
        .abs()
        / 1e-4;
    (forward, annuity)
}

/// Payer − receiver is the forward swap at the strike, `A·(F − K)` on the
/// swap's own legs, under either engine: the Hull-White kernel strikes on the
/// delivered swap through its basis spread, so the compounded leg's payment
/// lag is in it.
#[test]
fn payer_receiver_parity_holds_under_both_engines() {
    let m = market();
    for engine in [SwaptionEngine::Surface, SwaptionEngine::HullWhite] {
        let payer = swaption(STRIKE, Side::Payer).with_engine(engine);
        let receiver = swaption(STRIKE, Side::Receiver).with_engine(engine);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&payer.risk_factors().expect("declares"))
            .expect("resolves");
        let (forward, annuity) = forward_swap(&payer, &resolved);
        let want = annuity * (forward - STRIKE);
        let got = npv(&payer, &m) - npv(&receiver, &m);
        assert!(
            (got - want).abs() < 1e-9 * want.abs(),
            "{engine:?}: {got} vs {want}"
        );
    }
}

/// The Hull-White engine through the seam is the kernel on the same resolved
/// inputs, struck at the strike plus the basis spread
/// `(P(T) − P(tₙ))/A − F` that makes the par leg the swap's floating leg, and
/// it never asks for the surface.
#[test]
fn the_hull_white_engine_is_the_kernel() {
    let m = bare_market();
    let sw = swaption(STRIKE, Side::Payer).with_engine(SwaptionEngine::HullWhite);
    let factors = sw.risk_factors().expect("declares");
    assert_eq!(factors.swaption_vol, None);
    assert_eq!(factors.hull_white, Some(usd()));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view.resolve(&factors).expect("resolves");
    let through_seam = sw.npv(&resolved).expect("prices");
    let (dates, accruals): (Vec<Date>, Vec<f64>) = sw
        .underlying
        .periods_entered_on(expiry())
        .into_iter()
        .unzip();
    let (forward, annuity) = forward_swap(&sw, &resolved);
    let last = *dates.last().expect("a period");
    let par =
        resolved.disc.discount(expiry()).expect("df") - resolved.disc.discount(last).expect("df");
    let basis = par * NOTIONAL / annuity - forward;
    let direct = payer_swaption(
        &HullWhite::new(A, SIGMA).expect("model").lift::<f64>(),
        &resolved.disc,
        expiry(),
        &dates,
        &accruals,
        STRIKE + basis,
    )
    .expect("kernel")
        * NOTIONAL;
    assert!(
        (through_seam - direct).abs() < 1e-9 * direct,
        "{through_seam} vs {direct}"
    );
    assert!(through_seam > 0.0);
}

/// Values are bit-identical across modes.
#[test]
fn values_are_identical_across_modes() {
    let m = market();
    for engine in [SwaptionEngine::Surface, SwaptionEngine::HullWhite] {
        let sw = swaption(STRIKE, Side::Payer).with_engine(engine);
        let passive = npv(&sw, &m);
        let lifted = m.lift::<FirstOrderForward<f64>>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&sw.risk_factors().expect("declares"))
            .expect("resolves");
        let forward_value =
            <EuropeanSwaption as Priceable<FirstOrderForward<f64>>>::npv(&sw, &resolved)
                .expect("prices");
        assert_eq!(
            passive.to_bits(),
            forward_value.value().to_bits(),
            "{engine:?}"
        );
        let book = Book::new().with(Trade::new(
            "SW",
            AnyInstrument::EuropeanSwaption(Box::new(sw)),
            1.0,
        ));
        let (active, _) = book.risk_on(&m).expect("risks");
        assert_eq!(passive.to_bits(), active.to_bits(), "{engine:?}");
    }
}

/// Construction refuses what the formula cannot price.
#[test]
fn construction_is_validated() {
    assert_eq!(
        EuropeanSwaption::new(underlying(STRIKE), expiry(), f64::NAN, Side::Payer).err(),
        Some(SwaptionError::NonFiniteStrike)
    );
    assert!(matches!(
        EuropeanSwaption::new(underlying(STRIKE), d(2032, 6, 1), STRIKE, Side::Payer),
        Err(SwaptionError::ExpiryNotBeforeMaturity { .. })
    ));
    assert_eq!(
        BermudanSwaption::new(underlying(STRIKE), vec![], STRIKE, Side::Payer).err(),
        Some(SwaptionError::NoExerciseDates)
    );
    assert_eq!(
        BermudanSwaption::new(
            underlying(STRIKE),
            vec![d(2028, 1, 5), d(2027, 1, 5)],
            STRIKE,
            Side::Payer
        )
        .err(),
        Some(SwaptionError::ExerciseDatesNotAscending)
    );
    assert!(matches!(
        BermudanSwaption::new(
            underlying(STRIKE),
            vec![d(2027, 1, 5), d(2033, 1, 5)],
            STRIKE,
            Side::Payer
        ),
        Err(SwaptionError::ExpiryNotBeforeMaturity { .. })
    ));
    // An expired option is worth nothing rather than an error.
    let expired = EuropeanSwaption::new(underlying(STRIKE), d(2025, 6, 1), STRIKE, Side::Payer)
        .expect("valid at construction");
    assert_eq!(npv(&expired, &market()), 0.0);
}

// --- the Bermudan -------------------------------------------------------------

fn bermudan(dates: Vec<Date>, kind: Side) -> BermudanSwaption {
    BermudanSwaption::new(underlying(STRIKE), dates, STRIKE, kind).expect("well formed")
}

/// One exercise date at the European's expiry reduces to the Hull-White
/// European within the lattice's discretisation.
#[test]
fn a_single_exercise_reduces_to_the_european() {
    let m = bare_market();
    let european = npv(
        &swaption(STRIKE, Side::Payer).with_engine(SwaptionEngine::HullWhite),
        &m,
    );
    let single = npv(&bermudan(vec![expiry()], Side::Payer), &m);
    assert!(
        rel(single, european) < 5e-3,
        "lattice {single} vs analytic {european}"
    );
    // The receiver too.
    let european_r = npv(
        &swaption(STRIKE, Side::Receiver).with_engine(SwaptionEngine::HullWhite),
        &m,
    );
    let single_r = npv(&bermudan(vec![expiry()], Side::Receiver), &m);
    assert!(
        rel(single_r, european_r) < 5e-3,
        "lattice {single_r} vs analytic {european_r}"
    );
}

/// More exercise dates never lower the value. The sets share their last
/// date so the lattice grid — and its discretisation — is the same for all
/// three; only the exercise rights differ.
#[test]
fn more_exercise_dates_never_lower_the_value() {
    let m = bare_market();
    let last = d(2031, 1, 6);
    let one = npv(&bermudan(vec![last], Side::Payer), &m);
    let two = npv(&bermudan(vec![d(2029, 1, 5), last], Side::Payer), &m);
    let all = npv(
        &bermudan(
            vec![expiry(), d(2028, 1, 5), d(2029, 1, 5), d(2030, 1, 7), last],
            Side::Payer,
        ),
        &m,
    );
    assert!(two >= one, "{two} < {one}");
    assert!(all >= two, "{all} < {two}");
    assert!(all > one * 1.001, "{all} not above {one}");
    // And the full set is worth at least the single-expiry European.
    let european = npv(&bermudan(vec![expiry()], Side::Payer), &m);
    assert!(all >= european * (1.0 - 5e-3), "{all} < {european}");
}

/// The Bermudan values identically across modes and its risk lands on the
/// curve and the model parameters, never on a vol surface.
#[test]
fn the_bermudan_is_bookable_and_mode_identical() {
    let m = bare_market();
    let b = bermudan(vec![expiry(), d(2028, 1, 5), d(2029, 1, 5)], Side::Payer);
    let passive = npv(&b, &m);
    let book = Book::new().with(Trade::new(
        "B",
        AnyInstrument::BermudanSwaption(Box::new(b)),
        1.0,
    ));
    let (active, risk) = book.risk_on(&m).expect("risks");
    assert_eq!(passive.to_bits(), active.to_bits());
    assert!(risk.axes().contains(&RiskAxis::Rate));
    assert!(!risk.axes().contains(&RiskAxis::RateVol));
    let sigma_id = MarketInputId::Exogenous {
        label: hull_white_sigma_label(usd()),
    };
    assert!(risk.get(&sigma_id).is_some_and(|v| v > 0.0), "sigma vega");
}

/// The interpolated vol at the fixture's query, through the market's own lift.
#[test]
fn the_surface_read_matches_the_reference_interpolation() {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let smile = view.swaption_vol_view(usd()).expect("stored");
    let s = smile.grid().expect("a grid");
    let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), expiry());
    let tenor = DayCountFraction::Act365Fixed.year_fraction(expiry(), termination());
    assert!((s.vol(t, tenor) - 0.010_011_652_875_832).abs() < 1e-15);
    assert!((s.vol(1.5, 7.0) - 0.010_735_921_013_122).abs() < 1e-15);
    assert!((s.vol(2.75, 3.25) - 0.010_327_558_259_141).abs() < 1e-15);
    assert_eq!(s.vol(12.0, 5.0), 0.0115);
    assert_eq!(s.vol(2.0, 0.5), 0.0095);
}

// --- cash settlement ------------------------------------------------------------

/// Cash settlement in the par-yield convention pays on the fixed leg
/// discounted at the forward swap rate itself, compounded at the fixed
/// frequency from the swap's start — here the expiry itself, which the
/// underlying starts on: `DF(S)·N·Σ τₖ·(1 + F/f)^(−f·tₖ)`. (A spot-starting
/// underlying anchors two days later.) The value is
/// the physical one rescaled by the two annuities' ratio, payer–receiver
/// parity holds on the cash annuity, and the Hull-White engine refuses it.
#[test]
fn cash_settlement_prices_on_the_par_yield_annuity() {
    use helixrs::AnyCoupon;
    let m = market();
    let physical = swaption(STRIKE, Side::Payer);
    let cash = swaption(STRIKE, Side::Payer).with_settlement(SwaptionSettlement::Cash);
    let (v_phys, v_cash) = (npv(&physical, &m), npv(&cash, &m));
    assert!(
        v_cash > 0.0 && (v_cash - v_phys).abs() > 1.0,
        "{v_cash} vs {v_phys}"
    );

    // The two annuities by hand, from the underlying's own periods.
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&physical.risk_factors().expect("declares"))
        .expect("resolves");
    let forward = physical.par_rate(&resolved).expect("a forward");
    let a_phys = physical
        .underlying
        .fixed()
        .bpv(&resolved.disc)
        .expect("bpv")
        .abs()
        / 1e-4;
    let day_count = physical
        .underlying
        .fixed()
        .coupons()
        .iter()
        .find_map(|c| match c {
            AnyCoupon::Fixed(f) => Some(f.day_count),
            _ => None,
        })
        .expect("a fixed coupon");
    let periods = physical.underlying.periods_entered_on(expiry());
    let f = (f64::from(u32::try_from(periods.len()).expect("a few periods"))
        / physical.underlying.tenor_years())
    .round();
    let df = resolved.disc.discount(expiry()).expect("df");
    let a_cash: f64 = periods
        .iter()
        .map(|(pay, tau)| {
            tau * (1.0 + forward / f).powf(-f * day_count.year_fraction(expiry(), *pay))
        })
        .sum::<f64>()
        * df
        * physical.underlying.notional();
    assert!(
        (v_cash / v_phys - a_cash / a_phys).abs() < 1e-12,
        "cash/physical {} vs annuity ratio {}",
        v_cash / v_phys,
        a_cash / a_phys
    );
    // Parity on the cash annuity.
    let receiver = swaption(STRIKE, Side::Receiver).with_settlement(SwaptionSettlement::Cash);
    assert!(
        (v_cash - npv(&receiver, &m) - a_cash * (forward - STRIKE)).abs() < 1e-6,
        "payer − receiver = A_cash·(F − K)"
    );
    // The lattice has no par-yield annuity.
    let hw = swaption(STRIKE, Side::Payer)
        .with_engine(SwaptionEngine::HullWhite)
        .with_settlement(SwaptionSettlement::Cash);
    let err = npv_result(&hw, &m).expect_err("no cash settlement on the lattice");
    assert!(
        matches!(err, PricingError::UnsupportedForProduct { .. }),
        "{err}"
    );
}

// --- the swaption smile ---------------------------------------------------------

/// A swaption cube is quoted at spreads to the forward, so two swaptions either
/// side of it price off their own columns: `strike = atm_forward + spread`.
#[test]
fn two_strikes_read_their_own_column_of_the_cube() {
    // A cube whose wings are dearer than its middle, quoted at spreads.
    let cube = RateVolSurface::cube(
        vec![1.0, 3.0],
        vec![5.0],
        vec![-0.0050, 0.0, 0.0050],
        // The same column at both expiries, so the expiry collapse is inert
        // and the only thing under test is the strike axis. Varying it would
        // put a 0.09% expiry interpolation into the comparison.
        &[
            vec![vec![0.0120, 0.0090, 0.0130]],
            vec![vec![0.0120, 0.0090, 0.0130]],
        ],
        VolConvention::Normal,
    )
    .expect("well formed")
    .over_the_forward();
    let m = bare_market().with_swaption_vols(usd(), cube.clone());

    // The forward the spreads are measured from — the swaption's own par rate,
    // which the file already pins at 0.032443858235570.
    let probe = swaption(STRIKE, Side::Payer);
    let forward = {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let resolved = view
            .resolve(&probe.risk_factors().expect("declares"))
            .expect("resolves");
        probe.par_rate(&resolved).expect("forward")
    };

    // Struck at the forward the read is the middle column; struck 50bp above
    // it, the upper wing.
    let at_the_money = swaption(forward, Side::Payer);
    let out_of_the_money = swaption(forward + 0.0050, Side::Payer);
    let flat_middle = bare_market().with_swaption_vols(
        usd(),
        RateVolSurface::new(vec![1.0], vec![5.0], &[vec![0.0090]], VolConvention::Normal)
            .expect("flat"),
    );
    let flat_wing = bare_market().with_swaption_vols(
        usd(),
        RateVolSurface::new(vec![1.0], vec![5.0], &[vec![0.0130]], VolConvention::Normal)
            .expect("flat"),
    );
    let (cube_atm, flat_atm) = (npv(&at_the_money, &m), npv(&at_the_money, &flat_middle));
    assert!(
        (cube_atm - flat_atm).abs() / flat_atm.abs() < 1e-6,
        "at the money reads the middle column: {cube_atm} vs {flat_atm}"
    );
    let (cube_wing, flat_up) = (
        npv(&out_of_the_money, &m),
        npv(&out_of_the_money, &flat_wing),
    );
    assert!(
        (cube_wing - flat_up).abs() / flat_up.abs() < 1e-6,
        "50bp out reads the upper wing: {cube_wing} vs {flat_up}"
    );
}

/// A leg is valued against a market in one call, on its own declaration, and
/// a swaption's needs name the surface it reads.
#[test]
fn a_leg_values_in_one_call_and_a_swaption_lists_its_surface() {
    let m = market();
    let SwaptionUnderlying::Ois(swap) = underlying(STRIKE) else {
        panic!("an OIS")
    };
    let leg = &swap.floating;
    let discount = CollateralSpec::Currency(usd());
    let projections = leg.projections();
    assert_eq!(projections, vec!["USD-SOFR".to_owned()]);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&leg.risk_factors(&discount, &projections))
        .expect("resolves");
    let by_hand = leg
        .npv::<f64, _>(&resolved.disc, &resolved, &resolved.fixings)
        .expect("prices");
    let one_call = leg.npv_on(&m, &discount).expect("prices");
    assert_eq!(one_call.to_bits(), by_hand.to_bits());

    let needs = swaption(STRIKE, Side::Payer)
        .risk_factors()
        .expect("declares")
        .needs();
    assert!(
        needs.contains(&("swaption_vol".to_owned(), "USD".to_owned())),
        "{needs:?}"
    );
}

#[test]
fn implied_vol_preserves_the_swaption_displacement() {
    let smile = helixrs::SabrVolSurface::new(helixrs::SabrVolSurfaceTerms {
        expiries: vec![1., 5.],
        tenors: vec![1., 10.],
        formula: helixrs::SabrFormula::HaganLognormal,
        beta: 1.,
        shift: 0.02,
        atm_vols: &[vec![0.25; 2], vec![0.25; 2]],
        rhos: &[vec![0.; 2], vec![0.; 2]],
        nus: &[vec![0.; 2], vec![0.; 2]],
    })
    .expect("flat displaced smile");
    let m = bare_market().with_swaption_vols(usd(), smile);
    for kind in [Side::Payer, Side::Receiver] {
        let t = AnyInstrument::EuropeanSwaption(Box::new(swaption(STRIKE, kind)));
        let premium = npv(&t, &m);
        let recovered = t
            .implied_vol(&m, Some(premium))
            .expect("invert displaced premium");
        assert!((recovered - 0.25).abs() < 1e-9, "{recovered}");
    }
}
