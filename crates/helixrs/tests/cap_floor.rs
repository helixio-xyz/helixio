//! A cap or floor is a strip of options on a term index's coupons, priced
//! caplet by caplet off the currency's cap vol surface. What pins the pricer:
//! cap − floor is the swap identity per coupon, zero vol is intrinsic, a
//! fixing already observed is read from the store, the par rate is the
//! strip's ATM rate, and vega lands on the cap surface's nodes and nowhere
//! else.
//!
//! # Oracle
//!
//! The eleven caplet dates and optionlet vols the per-caplet strip is compared
//! with come from a comparison whose generator is not in this repository. They
//! are a loose cross-check, held to 3%, and not an external reference. Every
//! other expectation here is an identity or one of Helixio's own values,
//! pinned to detect regressions.

use crate::common::{d, eur};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::market::risk::axis_of;
use helixrs::statics::indices::registry;
use helixrs::{
    AnyIndex, AnyInstrument, Book, CapFloorError, CapFloorKind, CollateralSpec, Curve,
    DayCountFraction, FixingStore, InterestRateCapFloor, MarketContext, MarketInputId,
    PiecewiseDiscount, Priceable, PricingError, PricingRiskFactors, RateVolSurface, RiskAxis,
    Trade, VolConvention, YieldCurve,
};

const INDEX: &str = "EUR-EURIBOR-3M";
const NOTIONAL: f64 = 10_000_000.0;
const STRIKE: f64 = 0.0250;

fn valuation() -> Date {
    d(2026, 1, 1)
}
/// The strip starts two weeks on, so its first fixing is still to come.
fn effective() -> Date {
    d(2026, 1, 15)
}

/// A curve whose zero rate rises with maturity, so the forwards differ.
fn curve() -> Curve {
    let pillars: Vec<(Date, f64)> = [
        (d(2026, 7, 1), 0.020),
        (d(2027, 1, 1), 0.023),
        (d(2028, 1, 1), 0.027),
        (d(2031, 1, 1), 0.030),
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

fn surface(level: f64, convention: VolConvention) -> RateVolSurface {
    RateVolSurface::new(
        vec![0.5, 1.0, 2.0],
        vec![0.25, 0.5],
        &[
            vec![level, level * 1.1],
            vec![level * 1.2, level * 1.3],
            vec![level * 1.4, level * 1.5],
        ],
        convention,
    )
    .expect("well formed")
}

fn market(vols: Option<RateVolSurface>) -> MarketContext {
    let c = Arc::new(curve());
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&c))
        .with_projection(INDEX, c);
    match vols {
        Some(s) => m.with_cap_vols(eur(), s),
        None => m,
    }
}

fn index() -> helixrs::IborIndex {
    match registry::lookup(INDEX) {
        Some(AnyIndex::Ibor(i)) => i,
        _ => panic!("{INDEX} is a registered term index"),
    }
}

fn strip(kind: CapFloorKind, strike: f64) -> InterestRateCapFloor {
    InterestRateCapFloor::new(
        &index(),
        effective(),
        d(2028, 1, 15),
        NOTIONAL,
        strike,
        kind,
    )
    .expect("well formed")
}

fn price<P: Priceable<f64> + PricingRiskFactors>(
    p: &P,
    m: &MarketContext,
) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted)?;
    let resolved = view.resolve(&p.risk_factors()?)?;
    p.npv(&resolved)
}

fn par<P: Priceable<f64> + PricingRiskFactors>(p: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&p.risk_factors().expect("declares"))
        .expect("resolves");
    p.par_rate(&resolved).expect("an ATM rate")
}

/// `Σ N·τ·DF(pay)·(F − K)` over the strip's coupons, from the curve directly.
fn swap_identity(strip: &InterestRateCapFloor, strike: f64) -> f64 {
    let c = Arc::new(curve());
    let lifted = helixrs::market::context::ResolvedCurve::<f64>::lift(&c);
    strip
        .leg
        .coupons()
        .iter()
        .map(|coupon| {
            let (s, e) = (
                coupon.accrual_start().expect("a coupon"),
                coupon.accrual_end().expect("a coupon"),
            );
            let tau = coupon.year_fraction();
            let forward =
                (lifted.discount(s).expect("df") / lifted.discount(e).expect("df") - 1.0) / tau;
            NOTIONAL
                * tau
                * lifted.discount(coupon.payment_date()).expect("df")
                * (forward - strike)
        })
        .sum()
}

#[test]
fn the_strip_is_the_index_own_coupons() {
    let cap = strip(CapFloorKind::Cap, STRIKE);
    assert_eq!(cap.product_name_check(), "InterestRateCapFloor");
    assert_eq!(
        cap.leg.coupons().len(),
        8,
        "eight quarterly coupons over two years"
    );
    assert!((cap.tenor_years - 0.25).abs() < 1e-12);
    assert_eq!(cap.notional(), NOTIONAL);
    let needs = cap.risk_factors().expect("declares");
    assert_eq!(needs.cap_vol, Some(eur()));
    assert_eq!(needs.projection, Some(INDEX));
    assert!(matches!(
        InterestRateCapFloor::new(
            &index(),
            valuation(),
            valuation(),
            NOTIONAL,
            STRIKE,
            CapFloorKind::Cap
        ),
        Err(CapFloorError::EmptyStrip)
    ));
    assert!(matches!(
        InterestRateCapFloor::new(
            &index(),
            effective(),
            d(2028, 1, 15),
            NOTIONAL,
            f64::NAN,
            CapFloorKind::Cap
        ),
        Err(CapFloorError::NonFiniteStrike)
    ));
}

trait ProductNameCheck {
    fn product_name_check(&self) -> &'static str;
}
impl ProductNameCheck for InterestRateCapFloor {
    fn product_name_check(&self) -> &'static str {
        AnyInstrument::InterestRateCapFloor(Box::new(self.clone())).product_name()
    }
}

#[test]
fn cap_minus_floor_is_the_swap_under_either_convention() {
    for (convention, level) in [
        (VolConvention::Normal, 0.0080),
        (VolConvention::Lognormal, 0.30),
    ] {
        let m = market(Some(surface(level, convention)));
        let cap = price(&strip(CapFloorKind::Cap, STRIKE), &m).expect("prices");
        let floor = price(&strip(CapFloorKind::Floor, STRIKE), &m).expect("prices");
        assert!(cap > 0.0 && floor > 0.0);
        let identity = swap_identity(&strip(CapFloorKind::Cap, STRIKE), STRIKE);
        assert!(
            (cap - floor - identity).abs() < 1e-6,
            "{convention:?}: cap − floor = {} vs the swap {identity}",
            cap - floor
        );
        // At the strip's ATM rate the two are worth the same.
        let atm = par(&strip(CapFloorKind::Cap, STRIKE), &m);
        let cap_atm = price(&strip(CapFloorKind::Cap, atm), &m).expect("prices");
        let floor_atm = price(&strip(CapFloorKind::Floor, atm), &m).expect("prices");
        assert!(
            (cap_atm - floor_atm).abs() < 1e-6,
            "{convention:?}: {cap_atm} vs {floor_atm}"
        );
        assert!((swap_identity(&strip(CapFloorKind::Cap, atm), atm)).abs() < 1e-6);
    }
}

#[test]
fn vanishing_vol_is_intrinsic_and_a_fixed_coupon_reads_the_store() {
    // The surface refuses a zero node, so "no vol" is a vanishing one.
    let flat = market(Some(surface(1e-9, VolConvention::Normal)));
    let cap = strip(CapFloorKind::Cap, STRIKE);
    let intrinsic: f64 = {
        let c = Arc::new(curve());
        let lifted = helixrs::market::context::ResolvedCurve::<f64>::lift(&c);
        cap.leg
            .coupons()
            .iter()
            .map(|coupon| {
                let (s, e) = (
                    coupon.accrual_start().unwrap(),
                    coupon.accrual_end().unwrap(),
                );
                let tau = coupon.year_fraction();
                let f = (lifted.discount(s).unwrap() / lifted.discount(e).unwrap() - 1.0) / tau;
                NOTIONAL
                    * tau
                    * lifted.discount(coupon.payment_date()).unwrap()
                    * (f - STRIKE).max(0.0)
            })
            .sum()
    };
    let value = price(&cap, &flat).expect("prices");
    assert!(
        (value - intrinsic).abs() < 1e-3,
        "{value} vs intrinsic {intrinsic}"
    );

    // Value a day after the first fixing: that coupon reads the store, and
    // contributes its intrinsic whatever the vol.
    let first_fixing = cap.leg.coupons()[0].fixing_date().expect("a fixing");
    let later = first_fixing + jiff::Span::new().days(1);
    let c = Arc::new({
        let pillars: Vec<(Date, f64)> = [d(2027, 1, 1), d(2028, 1, 1), d(2031, 1, 1)]
            .into_iter()
            .map(|date| {
                let t = DayCountFraction::Act365Fixed.year_fraction(later, date);
                (date, (-0.025 * t).exp())
            })
            .collect();
        Curve::Piecewise(PiecewiseDiscount::from_discount_factors(later, &pillars).expect("curve"))
    });
    let fixed_at = 0.0400;
    let m = MarketContext::new(later)
        .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&c))
        .with_projection(INDEX, c)
        .with_cap_vols(eur(), surface(0.0080, VolConvention::Normal))
        .with_fixings(
            FixingStore::from_observations(&[(INDEX, first_fixing, fixed_at)])
                .expect("well formed"),
        );
    let with_fixing = price(&cap, &m).expect("prices");
    let inputs = m.lift::<f64>();
    let view = m.view(&inputs).unwrap();
    let factors = cap.risk_factors().unwrap();
    let v = view.resolve(&factors).unwrap();
    let rows = cap.optionlet_greeks(&v).unwrap();
    assert_eq!((rows[0].delta, rows[0].gamma, rows[0].vega), (0., 0., 0.));
    assert!(rows[0].price > 0.);
    let fixed = InterestRateCapFloor::on_coupons(
        vec![cap.leg.coupons()[0].clone()],
        STRIKE,
        CapFloorKind::Cap,
        eur(),
        INDEX,
        0.25,
        CollateralSpec::Currency(eur()),
    )
    .unwrap();
    assert!(
        AnyInstrument::InterestRateCapFloor(Box::new(fixed))
            .implied_vol(&m, None)
            .is_err()
    );
    let iv = AnyInstrument::InterestRateCapFloor(Box::new(cap.clone()))
        .implied_vol(&m, None)
        .unwrap();
    assert!((cap.npv_at_vol(&v, iv).unwrap() - with_fixing).abs() < 1e-5);
    let without = price(
        &strip(CapFloorKind::Cap, STRIKE),
        &market(None).with_cap_vols(eur(), surface(0.0080, VolConvention::Normal)),
    );
    assert!(without.is_ok());
    // Move the fixing: only the first caplet's intrinsic moves, by N·τ·DF·Δ.
    let m2 = MarketContext::new(later)
        .with_discount(CollateralSpec::Currency(eur()), Arc::new(curve_at(later)))
        .with_projection(INDEX, Arc::new(curve_at(later)))
        .with_cap_vols(eur(), surface(0.0080, VolConvention::Normal))
        .with_fixings(
            FixingStore::from_observations(&[(INDEX, first_fixing, fixed_at + 0.0010)])
                .expect("well formed"),
        );
    let moved = price(&cap, &m2).expect("prices");
    let first = &cap.leg.coupons()[0];
    let later_curve = Arc::new(curve_at(later));
    let df = helixrs::market::context::ResolvedCurve::<f64>::lift(&later_curve)
        .discount(first.payment_date())
        .expect("df");
    let expected = NOTIONAL * first.year_fraction() * df * 0.0010;
    assert!(
        (moved - with_fixing - expected).abs() < 1e-6,
        "the fixed caplet moved by {} not {expected}",
        moved - with_fixing
    );
}

fn curve_at(as_of: Date) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 1), d(2028, 1, 1), d(2031, 1, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of, date);
            (date, (-0.025 * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(as_of, &pillars).expect("curve"))
}

#[test]
fn vega_lands_on_the_cap_surface_only() {
    let m = market(Some(surface(0.0080, VolConvention::Normal)))
        .with_swaption_vols(eur(), surface(0.0080, VolConvention::Normal));
    let book = Book::new().with(Trade::new(
        "CAP-1",
        AnyInstrument::InterestRateCapFloor(Box::new(strip(CapFloorKind::Cap, STRIKE))),
        1.0,
    ));
    let (value, risk) = book.risk_on(&m).expect("values and risks");
    assert!((value - price(&strip(CapFloorKind::Cap, STRIKE), &m).expect("prices")).abs() < 1e-9);
    let vol_rows: Vec<&MarketInputId> = risk
        .entries()
        .iter()
        .filter(|e| axis_of(&e.id) == Some(RiskAxis::RateVol))
        .map(|e| &e.id)
        .collect();
    assert!(!vol_rows.is_empty(), "a cap has vega");
    assert!(
        vol_rows
            .iter()
            .all(|id| matches!(id, MarketInputId::CapVolNode { .. })),
        "{vol_rows:?}"
    );
    assert!(risk.axes().contains(&RiskAxis::Rate));
    // Without the surface the seam refuses, naming the currency.
    let err = price(&strip(CapFloorKind::Cap, STRIKE), &market(None)).expect_err("no surface");
    assert_eq!(err, PricingError::MissingCapVols { currency: eur() });
}

// --- caplet vols from term caps -------------------------------------------------

fn quotes(vols: &[f64]) -> Vec<helixrs::CapQuote> {
    [d(2027, 1, 15), d(2028, 1, 15), d(2029, 1, 15)]
        .into_iter()
        .zip(vols)
        .map(|(termination, vol)| helixrs::CapQuote {
            termination,
            vol: *vol,
        })
        .collect()
}

fn long_market() -> MarketContext {
    let c = Arc::new(curve());
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&c))
        .with_projection(INDEX, c)
}

#[test]
fn stripped_caplet_vols_reprice_every_term_cap_at_its_own_strike() {
    for (convention, vols) in [
        (VolConvention::Normal, [0.0070, 0.0085, 0.0095]),
        (VolConvention::Lognormal, [0.28, 0.33, 0.36]),
    ] {
        let m = long_market();
        let surface = helixrs::strip_caplet_vols(
            &index(),
            effective(),
            &quotes(&vols),
            None,
            true,
            helixrs::StripScheme::ConstantBetweenQuotes,
            convention,
            &m,
            helixrs::Tolerance {
                residual: 1e-13,
                ..helixrs::Tolerance::default()
            },
        )
        .expect("strips");
        let pinned = m.clone().with_cap_vols(eur(), surface.clone());
        for q in quotes(&vols) {
            // Each cap at its own ATM, once under its flat quote and once
            // under the stripped surface: the same number.
            let flat = m.clone().with_cap_vols(
                eur(),
                RateVolSurface::new(vec![1.0], vec![0.25], &[vec![q.vol]], convention)
                    .expect("flat"),
            );
            // The cap declares its surface for every measure, so its ATM is
            // read under the quoted flat one.
            let probe = InterestRateCapFloor::new(
                &index(),
                effective(),
                q.termination,
                NOTIONAL,
                0.0,
                CapFloorKind::Cap,
            )
            .expect("well formed")
            .without_first_caplet()
            .expect("more than one caplet");
            let atm = par(&probe, &flat);
            let cap = InterestRateCapFloor::new(
                &index(),
                effective(),
                q.termination,
                NOTIONAL,
                atm,
                CapFloorKind::Cap,
            )
            .expect("well formed")
            .without_first_caplet()
            .expect("more than one caplet");
            let quoted = price(&cap, &flat).expect("prices");
            let stripped = price(&cap, &pinned).expect("prices");
            assert!(
                ((stripped - quoted) / quoted).abs() < 1e-9,
                "{convention:?} {}: stripped {stripped} vs quoted {quoted}",
                q.termination
            );
        }
        // A rising term structure strips to caplet vols above the term vols
        // at the long end, and the surface has a node per caplet.
        let last = surface.parameters();
        assert_eq!(
            last.len(),
            11,
            "eleven caplets once the first is excluded, one node each"
        );
        assert!(
            last[10] > vols[2],
            "the last interval carries the rise: {}",
            last[10]
        );
        // The first cap is its own interval, so its vol is its quote — to the
        // solve's relative tolerance on the cap's value, not to the bit.
        assert!(
            (last[0] - vols[0]).abs() < 1e-6 * vols[0],
            "the first interval is the first quote: {} vs {}",
            last[0],
            vols[0]
        );
    }
}

#[test]
fn a_flat_term_structure_strips_flat_and_arbitrage_refuses() {
    let m = long_market();
    let flat = helixrs::strip_caplet_vols(
        &index(),
        effective(),
        &quotes(&[0.0080, 0.0080, 0.0080]),
        Some(STRIKE),
        true,
        helixrs::StripScheme::ConstantBetweenQuotes,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance::default(),
    )
    .expect("strips");
    assert!(flat.parameters().iter().all(|v| (v - 0.0080).abs() < 1e-10));
    // A 3Y cap quoted far below the 2Y one is worth less than its first two
    // years already are: no caplet vol reaches it.
    let err = helixrs::strip_caplet_vols(
        &index(),
        effective(),
        &quotes(&[0.0080, 0.0080, 0.0010]),
        Some(STRIKE),
        true,
        helixrs::StripScheme::ConstantBetweenQuotes,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance::default(),
    )
    .expect_err("the quotes admit arbitrage");
    assert!(
        matches!(err, PricingError::UnbracketedSolve { .. }),
        "{err}"
    );
    // Quotes must ascend in termination.
    let mut backwards = quotes(&[0.0080, 0.0080, 0.0080]);
    backwards.reverse();
    let err = helixrs::strip_caplet_vols(
        &index(),
        effective(),
        &backwards,
        Some(STRIKE),
        true,
        helixrs::StripScheme::ConstantBetweenQuotes,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance::default(),
    )
    .expect_err("not ascending");
    assert!(
        matches!(err, PricingError::UnsupportedForProduct { .. }),
        "{err}"
    );
}

// --- the schedule is the market's ----------------------------------------------

/// A cap from spot, forward-generated on the index's calendar, with the first
/// caplet excluded: the leg of a 3Y EUR cap traded on 2026-01-01 — a TARGET
/// holiday, so spot is two fixing days after the 2nd, 2026-01-06, and the
/// maturity 2029-01-06 rolls to the 8th — eleven caplets on these fixing,
/// accrual-start and accrual-end dates.
#[test]
fn the_strip_is_generated_forward_and_the_market_cap_drops_its_first_caplet() {
    // The termination is the unadjusted one, three years from spot; the last
    // accrual end rolls to the 8th on the index's calendar.
    let cap = InterestRateCapFloor::new(
        &index(),
        d(2026, 1, 6),
        d(2029, 1, 6),
        NOTIONAL,
        STRIKE,
        CapFloorKind::Cap,
    )
    .expect("well formed");
    assert_eq!(cap.leg.coupons().len(), 12, "twelve quarters from spot");
    let market_cap = cap.clone().without_first_caplet().expect("eleven remain");
    let reference = [
        ("2026-04-01", "2026-04-07", "2026-07-06"),
        ("2026-07-02", "2026-07-06", "2026-10-06"),
        ("2026-10-02", "2026-10-06", "2027-01-06"),
        ("2027-01-04", "2027-01-06", "2027-04-06"),
        ("2027-04-02", "2027-04-06", "2027-07-06"),
        ("2027-07-02", "2027-07-06", "2027-10-06"),
        ("2027-10-04", "2027-10-06", "2028-01-06"),
        ("2028-01-04", "2028-01-06", "2028-04-06"),
        ("2028-04-04", "2028-04-06", "2028-07-06"),
        ("2028-07-04", "2028-07-06", "2028-10-06"),
        ("2028-10-04", "2028-10-06", "2029-01-08"),
    ];
    let dates: Vec<(String, String, String)> = market_cap
        .leg
        .coupons()
        .iter()
        .map(|c| {
            (
                c.fixing_date().expect("a fixing").to_string(),
                c.accrual_start().expect("a start").to_string(),
                c.accrual_end().expect("an end").to_string(),
            )
        })
        .collect();
    let expected: Vec<(String, String, String)> = reference
        .iter()
        .map(|(f, s, e)| ((*f).to_owned(), (*s).to_owned(), (*e).to_owned()))
        .collect();
    assert_eq!(dates, expected, "the eleven recorded caplets");
    // One caplet cannot lose its first.
    let one = InterestRateCapFloor::new(
        &index(),
        d(2026, 1, 6),
        d(2026, 4, 6),
        NOTIONAL,
        STRIKE,
        CapFloorKind::Cap,
    )
    .expect("well formed");
    assert_eq!(one.leg.coupons().len(), 1);
    assert!(matches!(
        one.without_first_caplet(),
        Err(CapFloorError::EmptyStrip)
    ));
}

/// The per-caplet scheme: the term vol curve linear in time through the
/// quotes and extended at both ends, read at each caplet's maturity, each
/// caplet solved with the earlier ones fixed. Eleven recorded optionlet vols
/// for a 3Y strip at 2.5% on 1Y/2Y/3Y quotes of 70/85/95 bp normal are
/// reproduced to a few per cent: those read their term vols at tenor dates
/// counted from the valuation date, this strip at the instruments' own dates,
/// a few days apart — and a caplet's solve amplifies a small term-vol difference by an
/// order of magnitude, since it is the difference of two cumulative values.
#[test]
fn the_per_caplet_scheme_reproduces_the_reference_stripper() {
    let m = long_market();
    let quotes = [
        (d(2027, 1, 6), 0.0070),
        (d(2028, 1, 6), 0.0085),
        (d(2029, 1, 6), 0.0095),
    ]
    .map(|(termination, vol)| helixrs::CapQuote { termination, vol });
    let surface = helixrs::strip_caplet_vols(
        &index(),
        d(2026, 1, 6),
        &quotes,
        Some(STRIKE),
        true,
        helixrs::StripScheme::PerCaplet,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance {
            residual: 1e-13,
            ..helixrs::Tolerance::default()
        },
    )
    .expect("strips");
    // Each quoted cap reprices its own quote under this scheme too.
    let pinned = m.clone().with_cap_vols(eur(), surface.clone());
    for q in &quotes {
        let cap = InterestRateCapFloor::new(
            &index(),
            d(2026, 1, 6),
            q.termination,
            NOTIONAL,
            STRIKE,
            CapFloorKind::Cap,
        )
        .expect("well formed")
        .without_first_caplet()
        .expect("more than one caplet");
        let flat = m.clone().with_cap_vols(
            eur(),
            RateVolSurface::new(vec![1.0], vec![0.25], &[vec![q.vol]], VolConvention::Normal)
                .expect("flat"),
        );
        let (quoted, stripped) = (
            price(&cap, &flat).expect("prices"),
            price(&cap, &pinned).expect("prices"),
        );
        assert!(
            ((stripped - quoted) / quoted).abs() < 1e-9,
            "{}: {stripped} vs {quoted}",
            q.termination
        );
    }
    let reference = [
        0.0062207838,
        0.0066848366,
        0.0074403187,
        0.0083165275,
        0.0088883794,
        0.0094374632,
        0.0098191922,
        0.0101872084,
        0.0104346708,
        0.0106747874,
        0.0109572719,
    ];
    let ours = surface.parameters();
    assert_eq!(ours.len(), reference.len());
    for (i, (o, r)) in ours.iter().zip(&reference).enumerate() {
        assert!(
            ((o - r) / r).abs() < 3e-2,
            "caplet {i}: {o} vs recorded {r}"
        );
    }
    // Without a common strike the scheme has no column to strip.
    let err = helixrs::strip_caplet_vols(
        &index(),
        d(2026, 1, 6),
        &quotes,
        None,
        true,
        helixrs::StripScheme::PerCaplet,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance::default(),
    )
    .expect_err("no strike");
    assert!(
        matches!(err, PricingError::UnsupportedForProduct { .. }),
        "{err}"
    );
}

// --- a quoted cap matrix ---------------------------------------------------------

/// A skewed matrix: three terminations, three strikes, low vols in the middle.
fn matrix() -> (Vec<Date>, Vec<f64>, Vec<Vec<f64>>) {
    let terminations = vec![d(2027, 1, 6), d(2028, 1, 6), d(2029, 1, 6)];
    let strikes = vec![0.0150, 0.0250, 0.0400];
    let vols = vec![
        vec![0.0078, 0.0070, 0.0081],
        vec![0.0093, 0.0085, 0.0097],
        vec![0.0104, 0.0095, 0.0108],
    ];
    (terminations, strikes, vols)
}

fn smiled_strip(scheme: helixrs::StripScheme) -> (MarketContext, RateVolSurface) {
    let (terminations, strikes, vols) = matrix();
    let m = long_market();
    let surface = helixrs::strip_caplet_smile(
        &index(),
        d(2026, 1, 6),
        &terminations,
        &strikes,
        &vols,
        true,
        scheme,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance {
            residual: 1e-13,
            ..helixrs::Tolerance::default()
        },
    )
    .expect("strips");
    (m, surface)
}

#[test]
fn every_cap_in_the_quoted_matrix_reprices_off_its_own_strike_column() {
    for scheme in [
        helixrs::StripScheme::ConstantBetweenQuotes,
        helixrs::StripScheme::PerCaplet,
    ] {
        let (terminations, strikes, vols) = matrix();
        let (m, surface) = smiled_strip(scheme);
        assert_eq!(surface.strikes(), Some(&strikes[..]));
        assert_eq!(surface.len(), surface.expiries().len() * strikes.len());
        let pinned = m.clone().with_cap_vols(eur(), surface.clone());
        for (i, termination) in terminations.iter().enumerate() {
            for (j, strike) in strikes.iter().enumerate() {
                let cap = InterestRateCapFloor::new(
                    &index(),
                    d(2026, 1, 6),
                    *termination,
                    NOTIONAL,
                    *strike,
                    CapFloorKind::Cap,
                )
                .expect("well formed")
                .without_first_caplet()
                .expect("more than one caplet");
                let flat = m.clone().with_cap_vols(
                    eur(),
                    RateVolSurface::new(
                        vec![1.0],
                        vec![0.25],
                        &[vec![vols[i][j]]],
                        VolConvention::Normal,
                    )
                    .expect("flat"),
                );
                let (quoted, stripped) = (
                    price(&cap, &flat).expect("prices"),
                    price(&cap, &pinned).expect("prices"),
                );
                assert!(
                    ((stripped - quoted) / quoted).abs() < 1e-9,
                    "{scheme:?} {termination} @ {strike}: {stripped} vs {quoted}"
                );
            }
        }
        // The skew survives the strip: the middle column is the cheapest.
        let v = surface.view::<f64>();
        let e = surface.expiries()[surface.expiries().len() - 1];
        assert!(
            v.vol_at_strike(e, 0.25, strikes[1])
                .expect("an absolute smile")
                < v.vol_at_strike(e, 0.25, strikes[0])
                    .expect("an absolute smile")
        );
        assert!(
            v.vol_at_strike(e, 0.25, strikes[1])
                .expect("an absolute smile")
                < v.vol_at_strike(e, 0.25, strikes[2])
                    .expect("an absolute smile")
        );
    }
}

#[test]
fn one_strike_column_is_the_single_strike_stripper() {
    let (terminations, _, _) = matrix();
    let vols = [0.0070, 0.0085, 0.0095];
    let m = long_market();
    let column = helixrs::strip_caplet_smile(
        &index(),
        d(2026, 1, 6),
        &terminations,
        &[STRIKE],
        &vols.iter().map(|v| vec![*v]).collect::<Vec<_>>(),
        true,
        helixrs::StripScheme::PerCaplet,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance {
            residual: 1e-13,
            ..helixrs::Tolerance::default()
        },
    )
    .expect("strips");
    let single = helixrs::strip_caplet_vols(
        &index(),
        d(2026, 1, 6),
        &terminations
            .iter()
            .zip(&vols)
            .map(|(termination, vol)| helixrs::CapQuote {
                termination: *termination,
                vol: *vol,
            })
            .collect::<Vec<_>>(),
        Some(STRIKE),
        true,
        helixrs::StripScheme::PerCaplet,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance {
            residual: 1e-13,
            ..helixrs::Tolerance::default()
        },
    )
    .expect("strips");
    assert_eq!(column.expiries(), single.expiries());
    assert_eq!(column.parameters(), single.parameters());
    assert_eq!(column.strikes(), Some(&[STRIKE][..]));
    assert_eq!(single.strikes(), None);
}

#[test]
fn a_malformed_matrix_refuses() {
    let (terminations, strikes, vols) = matrix();
    let m = long_market();
    let strip = |strikes: &[f64], vols: &[Vec<f64>]| {
        helixrs::strip_caplet_smile(
            &index(),
            d(2026, 1, 6),
            &terminations,
            strikes,
            vols,
            true,
            helixrs::StripScheme::PerCaplet,
            VolConvention::Normal,
            &m,
            helixrs::Tolerance::default(),
        )
    };
    let mut ragged = vols.clone();
    ragged[1].pop();
    assert!(strip(&strikes, &ragged).is_err(), "a ragged matrix");
    assert!(
        strip(&[0.04, 0.015, 0.025], &vols).is_err(),
        "strikes out of order"
    );
    assert!(strip(&[], &vols).is_err(), "no strike");
    assert!(strip(&strikes, &vols[..2]).is_err(), "a missing row");
}

/// A cap smile is quoted at absolute strikes and a swaption smile at spreads
/// to the forward, so neither slot takes the other's surface. The bond-yield
/// slot takes no smile at all, its option's strike being a price.
#[test]
fn each_slot_refuses_the_other_axis() {
    let (_, absolute) = smiled_strip(helixrs::StripScheme::PerCaplet);
    let relative = absolute.clone().over_the_forward();

    // An absolute smile is not a swaption cube.
    let m = long_market().with_swaption_vols(eur(), absolute.clone());
    let lifted = m.lift::<f64>();
    let err = m
        .view(&lifted)
        .expect("view")
        .swaption_vol_view(eur())
        .expect_err("a cap smile is not a swaption cube");
    assert!(format!("{err}").contains("spreads to the forward"), "{err}");

    // And a swaption cube is not a cap surface.
    let m = long_market().with_cap_vols(eur(), relative.clone());
    let lifted = m.lift::<f64>();
    let err = m
        .view(&lifted)
        .expect("view")
        .cap_vol_view(eur())
        .expect_err("a swaption cube is not a cap surface");
    assert!(format!("{err}").contains("absolute strikes"), "{err}");

    // The bond-yield slot takes neither.
    for surface in [absolute, relative] {
        let m = long_market().with_bond_yield_vols("EUR", surface);
        let lifted = m.lift::<f64>();
        let err = m
            .view(&lifted)
            .expect("view")
            .bond_yield_vol_view("EUR")
            .expect_err("a bond option's strike is a price");
        assert!(format!("{err}").contains("at the money"), "{err}");
    }
}

#[test]
fn vega_lands_per_strike_on_a_smiled_surface() {
    let (m, surface) = smiled_strip(helixrs::StripScheme::PerCaplet);
    let strikes = surface.strikes().expect("smiled").to_vec();
    let pinned = m.with_cap_vols(eur(), surface);
    // Struck between the first two quoted columns.
    let between = f64::midpoint(strikes[0], strikes[1]);
    let book = Book::new().with(Trade::new(
        "CAP-SMILE",
        AnyInstrument::InterestRateCapFloor(Box::new(
            InterestRateCapFloor::new(
                &index(),
                d(2026, 1, 6),
                d(2028, 1, 6),
                NOTIONAL,
                between,
                CapFloorKind::Cap,
            )
            .expect("well formed"),
        )),
        1.0,
    ));
    let (_, risk) = book.risk_on(&pinned).expect("values and risks");
    let mut touched: Vec<i32> = risk
        .entries()
        .iter()
        .filter(|e| e.value.abs() > 0.0)
        .filter_map(|e| match e.id {
            MarketInputId::CapVolNode { strike_bp, .. } => strike_bp,
            _ => None,
        })
        .collect();
    touched.sort_unstable();
    touched.dedup();
    assert_eq!(
        touched,
        vec![
            helixrs::marketdata::rate_vol::rate_basis_points(strikes[0]),
            helixrs::marketdata::rate_vol::rate_basis_points(strikes[1])
        ],
        "only the two bracketing columns carry vega"
    );
}

// --- a cap on an overnight index -------------------------------------------------

const ON_INDEX: &str = "EUR-ESTR";

fn estr() -> helixrs::OvernightIndex {
    match registry::lookup(ON_INDEX).expect("a registered index") {
        helixrs::AnyIndex::Overnight(o) => o,
        _ => panic!("{ON_INDEX} is an overnight index"),
    }
}

fn overnight_cap(strike: f64) -> InterestRateCapFloor {
    InterestRateCapFloor::on_overnight(
        &estr(),
        effective(),
        d(2028, 1, 15),
        helixrs::Period::new(3, helixrs::PeriodUnit::Month),
        NOTIONAL,
        strike,
        CapFloorKind::Cap,
    )
    .expect("well formed")
}

fn on_market(vols: Option<RateVolSurface>) -> MarketContext {
    let c = Arc::new(curve());
    let m = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), Arc::clone(&c))
        .with_projection(ON_INDEX, c);
    match vols {
        Some(s) => m.with_cap_vols(eur(), s),
        None => m,
    }
}

#[test]
fn the_overnight_caplet_earns_a_third_of_its_accrual_period() {
    let m = on_market(Some(surface(0.0080, VolConvention::Normal)));
    let cap = overnight_cap(STRIKE);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("view");
    let factors = helixrs::market::context::RiskFactors::discounted_by(&cap.collateral)
        .projecting(&cap.index)
        .with_cap_vols(eur());
    let resolved = view.resolve(&factors).expect("resolves");
    let caplets = cap.caplets(&resolved).expect("caplets");
    assert!(
        caplets.len() >= 7,
        "a 2Y quarterly strip: {}",
        caplets.len()
    );
    for c in &caplets {
        // The expiry is the last fixing; the variance stops a third of the way
        // from the first fixing to it, so it is strictly shorter.
        assert!(
            c.variance_years < c.expiry_years,
            "{}: {} vs {}",
            c.fixing,
            c.variance_years,
            c.expiry_years
        );
        // And it is exactly start + (end − start)/3.
        let start = c.expiry_years - 0.25;
        let want = start + (c.expiry_years - start) / 3.0;
        assert!(
            (c.variance_years - want).abs() < 0.01,
            "{}: {} vs {want}",
            c.fixing,
            c.variance_years
        );
    }
    // The strip's axis is the coupon frequency, not the index's one-day tenor.
    assert!(
        (cap.tenor_years - 0.25).abs() < 1e-12,
        "{}",
        cap.tenor_years
    );
}

#[test]
fn a_term_caplet_earns_its_whole_expiry() {
    let m = market(Some(surface(0.0080, VolConvention::Normal)));
    let cap = strip(CapFloorKind::Cap, STRIKE);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("view");
    let factors = helixrs::market::context::RiskFactors::discounted_by(&cap.collateral)
        .projecting(&cap.index)
        .with_cap_vols(eur());
    let resolved = view.resolve(&factors).expect("resolves");
    for c in cap.caplets(&resolved).expect("caplets") {
        assert_eq!(c.variance_years, c.expiry_years, "{}", c.fixing);
    }
}

#[test]
fn the_overnight_cap_reads_the_frequency_column_and_is_intrinsic_at_no_vol() {
    // A surface whose quarterly and annual columns differ: the quarterly cap
    // must read the quarterly one.
    let two_column = RateVolSurface::new(
        vec![0.5, 3.0],
        vec![0.25, 1.0],
        &[vec![0.0080, 0.0200], vec![0.0080, 0.0200]],
        VolConvention::Normal,
    )
    .expect("well formed");
    let quarterly = RateVolSurface::new(
        vec![0.5, 3.0],
        vec![0.25],
        &[vec![0.0080], vec![0.0080]],
        VolConvention::Normal,
    )
    .expect("well formed");
    let cap = overnight_cap(STRIKE);
    let both = price(&cap, &on_market(Some(two_column))).expect("prices");
    let one = price(&cap, &on_market(Some(quarterly))).expect("prices");
    assert!((both - one).abs() < 1e-9, "{both} vs {one}");

    // Vanishing vol is intrinsic on the compounded forwards.
    let zero = RateVolSurface::new(vec![1.0], vec![0.25], &[vec![1e-12]], VolConvention::Normal)
        .expect("well formed");
    let m = on_market(Some(zero));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("view");
    let factors = helixrs::market::context::RiskFactors::discounted_by(&cap.collateral)
        .projecting(&cap.index)
        .with_cap_vols(eur());
    let resolved = view.resolve(&factors).expect("resolves");
    let intrinsic: f64 = cap
        .caplets(&resolved)
        .expect("caplets")
        .iter()
        .map(|c| c.weight * (c.forward - STRIKE).max(0.0))
        .sum();
    let priced = price(&cap, &m).expect("prices");
    assert!((priced - intrinsic).abs() < 1e-6, "{priced} vs {intrinsic}");
}

/// A backward-looking caplet keeps moving while its period runs, so it earns
/// a third of the accrual period *on top of* the variance a term caplet fixing
/// at the same start earns. The compounded strip is therefore worth more, not
/// less, off one flat surface.
#[test]
fn the_overnight_cap_earns_more_variance_than_the_term_cap() {
    let flat = surface(0.0080, VolConvention::Normal);
    let on = price(&overnight_cap(STRIKE), &on_market(Some(flat.clone()))).expect("prices");
    let term = price(
        &InterestRateCapFloor::new(
            &index(),
            effective(),
            d(2028, 1, 15),
            NOTIONAL,
            STRIKE,
            CapFloorKind::Cap,
        )
        .expect("well formed"),
        &market(Some(flat)),
    )
    .expect("prices");
    // Same dates, same strike, same flat vol: each backward-looking caplet
    // earns its accrual start plus a third of its period, where the term
    // caplet earns only to its fixing.
    assert!(on > term, "overnight {on} vs term {term}");
    assert!(
        (on / term) < 1.2,
        "but a third of a quarter is a small excess: {}",
        on / term
    );
}

#[test]
fn the_stripper_takes_an_overnight_cap() {
    let m = on_market(None);
    let quotes: Vec<helixrs::CapQuote> = [d(2027, 1, 15), d(2028, 1, 15)]
        .into_iter()
        .zip([0.0070, 0.0085])
        .map(|(termination, vol)| helixrs::CapQuote { termination, vol })
        .collect();
    let build = |termination: Date| {
        InterestRateCapFloor::on_overnight(
            &estr(),
            effective(),
            termination,
            helixrs::Period::new(3, helixrs::PeriodUnit::Month),
            NOTIONAL,
            STRIKE,
            CapFloorKind::Cap,
        )
        .expect("well formed")
    };
    let surface = helixrs::strip_overnight_caplet_vols(
        &estr(),
        effective(),
        helixrs::Period::new(3, helixrs::PeriodUnit::Month),
        &quotes,
        Some(STRIKE),
        helixrs::StripScheme::ConstantBetweenQuotes,
        VolConvention::Normal,
        &m,
        helixrs::Tolerance {
            residual: 1e-13,
            ..helixrs::Tolerance::default()
        },
    )
    .expect("strips");
    let pinned = m.clone().with_cap_vols(eur(), surface);
    for q in &quotes {
        let cap = build(q.termination);
        let flat = m.clone().with_cap_vols(
            eur(),
            RateVolSurface::new(vec![1.0], vec![0.25], &[vec![q.vol]], VolConvention::Normal)
                .expect("flat"),
        );
        let (quoted, stripped) = (
            price(&cap, &flat).expect("prices"),
            price(&cap, &pinned).expect("prices"),
        );
        assert!(
            ((stripped - quoted) / quoted).abs() < 1e-9,
            "{}: {stripped} vs {quoted}",
            q.termination
        );
    }
}

/// One projection rule for every term coupon. A strip from 2026-01-06 has
/// periods whose boundaries rolled off a holiday or a weekend — the one from
/// 2026-04-07, after Easter Monday, ends on 07-06 while its index matures on
/// 07-07 — so a cap projected over its accruals and a swap projected over the
/// index window would part. They do not: cap less floor at one strike is the
/// swap on the index-window forwards, and a strip on a swap leg's own coupons
/// is the same strip.
#[test]
fn a_cap_less_a_floor_is_the_swap_on_rolled_dates() {
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, ibor_leg_on_index};
    use helixrs::{AnyCoupon, Direction, Schedule, StubPeriodType};

    let m = market(Some(surface(0.30, VolConvention::Lognormal)));
    let (start, end) = (d(2026, 1, 6), d(2031, 1, 6));
    let price = |p: &InterestRateCapFloor| price(p, &m).expect("prices");
    let cap = InterestRateCapFloor::new(&index(), start, end, NOTIONAL, STRIKE, CapFloorKind::Cap)
        .expect("well formed");
    let floor =
        InterestRateCapFloor::new(&index(), start, end, NOTIONAL, STRIKE, CapFloorKind::Floor)
            .expect("well formed");

    // The swap identity on each coupon's index window, straight off the curve.
    let c = Arc::new(curve());
    let lifted = helixrs::market::context::ResolvedCurve::<f64>::lift(&c);
    let mut rolled = 0;
    let swap: f64 = cap
        .leg
        .coupons()
        .iter()
        .map(|coupon| {
            let AnyCoupon::Ibor(ib) = coupon else {
                panic!("a term coupon")
            };
            let window = ib
                .fixing_window
                .expect("a regular period reads its index window");
            if window.end != ib.accrual_end {
                rolled += 1;
            }
            let forward = (lifted.discount(window.start).expect("df")
                / lifted.discount(window.end).expect("df")
                - 1.0)
                / window.tau;
            NOTIONAL
                * ib.accrual
                * lifted.discount(ib.payment_date).expect("df")
                * (forward - STRIKE)
        })
        .sum();
    assert!(
        rolled > 0,
        "the strip has periods whose accrual and window differ"
    );
    let parity = price(&cap) - price(&floor);
    assert!((parity - swap).abs() < 1e-6, "{parity} vs {swap}");

    // The same strip built on a swap leg's coupons prices the same.
    let schedule = Schedule::builder(start, end, index().tenor, index().fixing_calendar.as_ref())
        .with_business_day_convention(index().business_day_convention)
        .with_stub(StubPeriodType::ShortFinal)
        .with_end_of_month(index().end_of_month)
        .build()
        .expect("a schedule");
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: index().day_count,
        currency: eur(),
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    let on_swap_coupons = InterestRateCapFloor::on_coupons(
        ibor_leg_on_index(&schedule, &terms, &index(), 1.0, 0.0)
            .coupons()
            .to_vec(),
        STRIKE,
        CapFloorKind::Cap,
        eur(),
        INDEX,
        0.25,
        CollateralSpec::Currency(eur()),
    )
    .expect("a strip");
    assert!((price(&on_swap_coupons) - price(&cap)).abs() < 1e-9);
}

/// The index's quarterly coupons over two years, each paying `gearing·L +
/// spread`.
fn geared_coupons(gearing: f64, spread: f64) -> Vec<helixrs::AnyCoupon> {
    use helixrs::cashflows::legs::{LegTerms, PaymentRule, ibor_leg_on_index};
    use helixrs::{Direction, Schedule, StubPeriodType};
    let schedule = Schedule::builder(
        effective(),
        d(2028, 1, 15),
        index().tenor,
        index().fixing_calendar.as_ref(),
    )
    .with_business_day_convention(index().business_day_convention)
    .with_stub(StubPeriodType::ShortFinal)
    .with_end_of_month(index().end_of_month)
    .build()
    .expect("a schedule");
    let terms = LegTerms {
        notional: NOTIONAL,
        day_count: index().day_count,
        currency: eur(),
        direction: Direction::Receive,
        payment: PaymentRule::none(),
    };
    ibor_leg_on_index(&schedule, &terms, &index(), gearing, spread)
        .coupons()
        .to_vec()
}

fn strip_on(
    coupons: Vec<helixrs::AnyCoupon>,
    strike: f64,
    kind: CapFloorKind,
) -> Result<InterestRateCapFloor, CapFloorError> {
    InterestRateCapFloor::on_coupons(
        coupons,
        strike,
        kind,
        eur(),
        INDEX,
        0.25,
        CollateralSpec::Currency(eur()),
    )
}

/// A coupon paying `g·L + s`, capped at `K`, is an option on the index rate:
/// `g` caps at `(K − s)/g` for a positive gearing, `|g|` floors at the same
/// strike for a negative one. The oracle is that payoff identity, priced as a
/// strip on the index's own coupons.
#[test]
fn a_cap_on_a_geared_or_spread_coupon_is_an_option_on_the_index_rate() {
    for convention in [VolConvention::Lognormal, VolConvention::Normal] {
        let level = if convention == VolConvention::Normal {
            0.008
        } else {
            0.30
        };
        let m = market(Some(surface(level, convention)));
        let value = |strip: &InterestRateCapFloor| price(strip, &m).expect("prices");
        for (gearing, spread, strike, kind, copies, on_index, at) in [
            // L + 1% capped at 4%: a cap on L at 3%.
            (
                1.0,
                0.01,
                0.04,
                CapFloorKind::Cap,
                1.0,
                CapFloorKind::Cap,
                0.03,
            ),
            // 2L capped at 6%: two caps on L at 3%.
            (
                2.0,
                0.0,
                0.06,
                CapFloorKind::Cap,
                2.0,
                CapFloorKind::Cap,
                0.03,
            ),
            // 7% − 2L capped at 3.5%: two floors on L at 1.75%.
            (
                -2.0,
                0.07,
                0.035,
                CapFloorKind::Cap,
                2.0,
                CapFloorKind::Floor,
                0.0175,
            ),
            // 7% − 2L floored at 1%: two caps on L at 3%.
            (
                -2.0,
                0.07,
                0.01,
                CapFloorKind::Floor,
                2.0,
                CapFloorKind::Cap,
                0.03,
            ),
            // 1.5L − 0.5% floored at 2.5%: one and a half floors on L at 2%.
            (
                1.5,
                -0.005,
                0.025,
                CapFloorKind::Floor,
                1.5,
                CapFloorKind::Floor,
                0.02,
            ),
        ] {
            let geared = strip_on(geared_coupons(gearing, spread), strike, kind)
                .expect("one gearing, one spread");
            let bare = strip_on(geared_coupons(1.0, 0.0), at, on_index).expect("bare");
            let (geared, replicated) = (value(&geared), copies * value(&bare));
            assert!(
                replicated > 0.0,
                "{gearing} {spread} {strike}: nothing to compare"
            );
            assert!(
                (geared - replicated).abs() < 1e-6,
                "{convention:?} {gearing}·L + {spread} at {strike}: {geared} vs {replicated}"
            );
        }
    }
}

/// A coupon that does not move with the index carries no option on it, and
/// coupons on different terms have no one strike on the index rate.
#[test]
fn coupons_without_one_gearing_and_spread_are_refused() {
    assert_eq!(
        strip_on(geared_coupons(0.0, 0.03), 0.02, CapFloorKind::Cap).unwrap_err(),
        CapFloorError::UngearedCoupons
    );
    let mut mixed = geared_coupons(1.0, 0.0);
    mixed.extend(geared_coupons(1.0, 0.01));
    assert_eq!(
        strip_on(mixed, 0.03, CapFloorKind::Cap).unwrap_err(),
        CapFloorError::UnevenCouponTerms
    );
}

/// A stub is not a regular period: a strip ending four months past a whole
/// number of quarters projects its short final coupon over its own accrual
/// (the stand-in for ISDA 2006 s8.3 interpolation), every other coupon over
/// the index window.
#[test]
fn a_stub_projects_over_its_own_accrual() {
    use helixrs::AnyCoupon;
    let strip = InterestRateCapFloor::new(
        &index(),
        d(2026, 1, 6),
        d(2027, 2, 8),
        NOTIONAL,
        STRIKE,
        CapFloorKind::Cap,
    )
    .expect("well formed");
    let coupons = strip.leg.coupons();
    let (last, regular) = coupons.split_last().expect("coupons");
    for c in regular {
        let AnyCoupon::Ibor(ib) = c else {
            panic!("a term coupon")
        };
        assert!(
            ib.fixing_window.is_some(),
            "{} reads its index window",
            ib.accrual_start
        );
    }
    let AnyCoupon::Ibor(stub) = last else {
        panic!("a term coupon")
    };
    assert!(
        (stub.accrual_end - stub.accrual_start).get_days() < 60,
        "the final period is a stub"
    );
    assert!(
        stub.fixing_window.is_none(),
        "the stub projects over its accrual"
    );
}

#[test]
fn flat_cap_iv_and_optionlet_risk_follow_surface_time() {
    for (convention, level) in [
        (VolConvention::Normal, 0.008),
        (VolConvention::Lognormal, 0.25),
    ] {
        let vols = RateVolSurface::new(
            vec![0.5, 2.],
            vec![0.25],
            &[vec![level], vec![level]],
            convention,
        )
        .unwrap()
        .with_day_count(DayCountFraction::Act360);
        let m = market(Some(vols));
        let inputs = m.lift::<f64>();
        let view = m.view(&inputs).unwrap();
        let mut book = Book::new();
        for (label, kind) in [("cap", CapFloorKind::Cap), ("floor", CapFloorKind::Floor)] {
            let trade = strip(kind, STRIKE);
            let factors = trade.risk_factors().unwrap();
            let v = view.resolve(&factors).unwrap();
            let rows = trade.optionlet_greeks(&v).unwrap();
            let pv = trade.npv(&v).unwrap();
            assert!((rows.iter().map(|r| r.price).sum::<f64>() - pv).abs() < 1e-8);
            assert!((trade.npv_at_vol(&v, level).unwrap() - pv).abs() < 1e-8);
            assert!(trade.npv_at_vol(&v, -0.1).is_err());
            let option = AnyInstrument::InterestRateCapFloor(Box::new(trade));
            assert!((option.implied_vol(&m, Some(pv)).unwrap() - level).abs() < 1e-9);
            assert!(option.implied_vol(&m, Some(-1.)).is_err());
            book = book.with(Trade::new(label, option, 1.));
        }
        assert!((book.implied_vol_on(&m, None).unwrap() - level).abs() < 1e-9);
    }
}
