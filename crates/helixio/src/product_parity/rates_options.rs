use super::*;

use crate::products::{callable_swap, cms_swap, interest_rate_cap_floor};
use helixrs::cashflows::coupons::RatePayoff;
use helixrs::cashflows::legs::{LegTerms, PaymentRule, fixed_rate_leg};
use helixrs::instruments::swaptions::{CallableBy, CallableSwap};
use helixrs::market::cms::{CmsSwap, SwapIndex};
use helixrs::marketdata::rate_vol::{RateVolSurface, VolConvention};
use helixrs::{
    CapFloorKind, Collar, Direction, InterestRateCapFloor, Schedule, StubPeriodType,
    SwaptionUnderlying,
};

/// The cap vol grid both markets pin: expiry × index tenor, in years, normal.
const CAP_EXPIRIES: [f64; 4] = [0.25, 1.0, 5.0, 10.0];
const CAP_TENORS: [f64; 3] = [0.25, 0.5, 1.0];
const CAP_VOLS: [[f64; 3]; 4] = [
    [0.0085, 0.0088, 0.0090],
    [0.0092, 0.0095, 0.0097],
    [0.0101, 0.0104, 0.0106],
    [0.0098, 0.0100, 0.0102],
];

fn py_cap_vols() -> PyRateVolSurface {
    PyRateVolSurface::new(
        CAP_EXPIRIES.to_vec(),
        CAP_TENORS.to_vec(),
        CAP_VOLS.iter().map(|row| row.to_vec()).collect(),
        vc("normal"),
        dc(ACT365),
    )
    .expect("well formed")
}

fn core_cap_vols() -> RateVolSurface {
    let rows: Vec<Vec<f64>> = CAP_VOLS.iter().map(|row| row.to_vec()).collect();
    RateVolSurface::new(
        CAP_EXPIRIES.to_vec(),
        CAP_TENORS.to_vec(),
        &rows,
        VolConvention::Normal,
    )
    .expect("well formed")
    .with_day_count(DayCountFraction::Act365Fixed)
}

/// Caps and floors, CMS swaps and callable swaps against their cores.
///
/// The EUR market is flat: an ESTR-discounted curve, EURIBOR 3M and 6M
/// projections, a normal cap grid and a flat normal swaption grid (what a CMS
/// coupon's TSR replication reads). The USD market is the swaption fixture's
/// SOFR curve and swaption grid, with the same cap grid and a Hull-White pin
/// for the callable swap's lattice.
#[test]
pub(super) fn rates_options_match_the_core() {
    let val = d(2026, 1, 1);
    let dates = [d(2027, 1, 1), d(2036, 1, 1), d(2046, 1, 1)];
    let swaption_grid = || {
        (
            vec![0.25, 1.0, 5.0, 10.0],
            vec![1.0, 10.0, 30.0],
            vec![vec![0.0080, 0.0085, 0.0090]; 4],
        )
    };
    let (sx, st, sv) = swaption_grid();
    let py_swaption_vols =
        PyRateVolSurface::new(sx, st, sv, vc("normal"), dc(ACT365)).expect("well formed");
    let (sx, st, sv) = swaption_grid();
    let core_swaption_vols = RateVolSurface::new(sx, st, &sv, VolConvention::Normal)
        .expect("well formed")
        .with_day_count(DayCountFraction::Act365Fixed);
    let m = PyMarket::new(Some(val))
        .with_discount("EUR", &py_flat(val, 0.024, &dates), None)
        .expect("a currency")
        .projecting("EUR-EURIBOR-3M", &py_flat(val, 0.026, &dates))
        .expect("a registered index")
        .projecting("EUR-EURIBOR-6M", &py_flat(val, 0.027, &dates))
        .expect("a registered index")
        .with_cap_vols("EUR", (&py_cap_vols()).into())
        .expect("a currency")
        .with_swaption_vols("EUR", (&py_swaption_vols).into())
        .expect("a currency");
    let c = CoreMarket::new(val)
        .with_discount(
            CollateralSpec::Currency(eur()),
            Arc::new(core_flat(val, 0.024, &dates)),
        )
        .with_projection("EUR-EURIBOR-3M", Arc::new(core_flat(val, 0.026, &dates)))
        .with_projection("EUR-EURIBOR-6M", Arc::new(core_flat(val, 0.027, &dates)))
        .with_cap_vols(eur(), core_cap_vols())
        .with_swaption_vols(eur(), core_swaption_vols);

    // The cap or floor on a term index, with and without its first caplet.
    let Some(AnyIndex::Ibor(euribor)) = indices::lookup("EUR-EURIBOR-3M") else {
        panic!("a term index")
    };
    let (effective, termination) = (d(2026, 3, 4), d(2031, 3, 4));
    for (kind, strike, excluded) in [
        ("cap", 0.028, false),
        ("cap", 0.028, true),
        ("floor", 0.024, false),
    ] {
        let py = interest_rate_cap_floor(
            "EUR-EURIBOR-3M",
            effective,
            termination,
            NOTIONAL,
            strike,
            crate::vocab::Named::parsed(kind),
            Some(excluded),
            None,
        )
        .expect("well specified");
        let core_kind = if kind == "cap" {
            CapFloorKind::Cap
        } else {
            CapFloorKind::Floor
        };
        let mut core = InterestRateCapFloor::new(
            &euribor,
            effective,
            termination,
            NOTIONAL,
            strike,
            core_kind,
        )
        .expect("well specified");
        if excluded {
            core = core.without_first_caplet().expect("more than one caplet");
        }
        assert_eq!(py_npv(&py, &m), core_npv(&core, &c), "{kind} {excluded}");
    }

    // The CMS swap: a quarterly 10Y CMS leg received against an annual fixed
    // leg, plain and with every coupon capped.
    let calendar = helixrs::statics::calendars::center("EUTA");
    let py_schedule = crate::calendars::schedule(
        d(2027, 1, 6),
        d(2030, 1, 6),
        pd("3M"),
        &crate::calendars::PyCalendar::of(Arc::clone(&calendar), "EUTA"),
        bdc("ModFollowing"),
        crate::vocab::Named::parsed("None"),
        crate::vocab::Named::parsed("ShortFinal"),
        false,
        None,
        None,
        None,
        None,
    )
    .expect("a schedule");
    let core_schedule = Schedule::builder(
        d(2027, 1, 6),
        d(2030, 1, 6),
        Period::new(3, PeriodUnit::Month),
        calendar.as_ref(),
    )
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule");
    let annual = Schedule::builder(
        d(2027, 1, 6),
        d(2030, 1, 6),
        Period::new(12, PeriodUnit::Month),
        calendar.as_ref(),
    )
    .with_stub(StubPeriodType::ShortFinal)
    .build()
    .expect("a schedule");
    // The other leg is built once in the core and handed to both surfaces.
    let fixed = fixed_rate_leg(
        &annual,
        &LegTerms {
            notional: NOTIONAL,
            day_count: DayCountFraction::Thirty360,
            currency: eur(),
            direction: Direction::Pay,
            payment: PaymentRule::none(),
        },
        0.03,
    );
    let py_fixed = crate::legs::wrap(&fixed, CollateralSpec::Currency(eur()));
    let index = || SwapIndex::new("EUR-EURIBOR-6M-IRS", "10Y".parse().expect("a tenor"));
    for cap in [None, Some(0.035)] {
        let py = cms_swap(
            "EUR-EURIBOR-6M-IRS".into(),
            crate::Tenor::parsed("10Y"),
            &py_schedule,
            dc("ACT/360"),
            NOTIONAL,
            &py_fixed,
            1.0,
            0.0010,
            0.01,
            crate::vocab::Named::parsed("receive"),
            cap,
            None,
            None,
            None,
            false,
            helixrs::Digital::DEFAULT_GAP,
        )
        .expect("well specified");
        let mut core = CmsSwap::new(helixrs::CmsSwapTerms {
            index: index().expect("an index"),
            schedule: &core_schedule,
            day_count: DayCountFraction::Act360,
            notional: NOTIONAL,
            gearing: 1.0,
            spread: 0.0010,
            mean_reversion: 0.01,
            direction: Direction::Receive,
            other: fixed.clone(),
        })
        .expect("well specified");
        if let Some(cap) = cap {
            core = core
                .with_payoff(RatePayoff::Collar(
                    Collar::new(Some(cap), None).expect("a collar"),
                ))
                .expect("a payoff");
        }
        assert_eq!(py_npv(&py, &m), core_npv(&core, &c), "{cap:?}");
        if cap.is_none() {
            // A capped leg is not affine in its spread, so only the plain one has
            // a par spread.
            assert_eq!(py_par_spread(&py, &m), core_par_spread(&core, &c));
        }
    }

    // The USD side: the swaption fixture's market, with the cap grid and the
    // Hull-White pin added.
    let (m, c, swap, core_swap) = swaption_fixture();
    let sigma = 0.010_780_951_457;
    let m = m
        .with_cap_vols("USD", (&py_cap_vols()).into())
        .expect("a currency")
        .with_hull_white("USD", 0.03, crate::PyHullWhitePin::Flat(sigma))
        .expect("a currency");
    let c = c
        .with_cap_vols(usd(), core_cap_vols())
        .with_pinned_input(hull_white_mean_reversion_label(usd()), 0.03)
        .with_pinned_input(hull_white_sigma_label(usd()), sigma);

    // A floor on the overnight index, compounding quarterly.
    let Some(AnyIndex::Overnight(sofr)) = indices::lookup("USD-SOFR") else {
        panic!("an overnight index")
    };
    let py = interest_rate_cap_floor(
        "USD-SOFR",
        d(2026, 4, 1),
        d(2029, 4, 2),
        NOTIONAL,
        0.029,
        crate::vocab::Named::parsed("floor"),
        None,
        Some(pd("3M")),
    )
    .expect("well specified");
    let core = InterestRateCapFloor::on_overnight(
        &sofr,
        d(2026, 4, 1),
        d(2029, 4, 2),
        Period::new(3, PeriodUnit::Month),
        NOTIONAL,
        0.029,
        CapFloorKind::Floor,
    )
    .expect("well specified");
    assert_eq!(py_npv(&py, &m), core_npv(&core, &c));

    // The callable swap, cancellable by either side, on the lattice.
    let underlying = || match &core_swap {
        AnyInstrument::Ois(s) => SwaptionUnderlying::Ois(s.clone()),
        AnyInstrument::Vanilla(s) => SwaptionUnderlying::Vanilla(s.clone()),
        other => panic!("a swap, not a {}", other.product_name()),
    };
    let exercises = vec![d(2028, 1, 5), d(2029, 1, 5), d(2030, 1, 7)];
    for (side, core_side) in [
        ("holder", CallableBy::Holder),
        ("counterparty", CallableBy::Counterparty),
    ] {
        let py = callable_swap(&swap, exercises.clone(), crate::vocab::Named::parsed(side))
            .expect("well specified");
        let core =
            CallableSwap::new(underlying(), exercises.clone(), core_side).expect("well specified");
        assert_eq!(py_npv(&py, &m), core_npv(&core, &c), "{side}");
    }
}
