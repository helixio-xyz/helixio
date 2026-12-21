//! The single-barrier equity option against recorded
//! figures: every kind, call and put, struck either side of
//! the barrier, with and without a rebate, on spot 100, a flat 1% rate and a
//! flat 20% vol, both ACT/365F, from 8 Oct 2014 to 8 Jan 2015.
//!
//! # Oracle
//!
//! The figures this file calls recorded or reference figures are Helixio's own
//! values, pinned to detect regressions.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::market::risk::axis_of;
use helixrs::marketdata::rate_vol::VolConvention;
use helixrs::{
    AnyInstrument, BarrierKind, Book, CollateralSpec, Curve, EquityOption, EquityOptionError,
    FutureOptionVolSurface, MarketContext, OptionKind, PiecewiseDiscount, Priceable, PricingError,
    PricingRiskFactors, RiskAxis, Trade,
};

const NAME: &str = "ACME";

fn market(spot: f64) -> MarketContext {
    let today = d(2014, 10, 8);
    let pillar = d(2030, 1, 1);
    let days = f64::from((pillar - today).get_days());
    let curve = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(today, &[(pillar, (-0.01 * days / 365.0).exp())])
            .expect("flat"),
    );
    MarketContext::new(today)
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve))
        .with_equity_spot(NAME, spot)
        .expect("a spot")
        .with_equity_vols(
            NAME,
            FutureOptionVolSurface::flat(today, 0.20, VolConvention::Lognormal).expect("flat"),
        )
}

fn option(kind: OptionKind, strike: f64) -> EquityOption {
    EquityOption::new(NAME, usd(), kind, strike, d(2015, 1, 8), 1.0).expect("well formed")
}

fn npv(o: &EquityOption, m: &MarketContext) -> Result<f64, PricingError> {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    o.npv(&view.resolve(&o.risk_factors().expect("declares"))?)
}

/// `(kind, barrier, option, strike, rebate, the recorded NPV)`.
const REFERENCE: [(BarrierKind, f64, OptionKind, f64, f64, f64); 32] = {
    use BarrierKind::{DownIn, DownOut, UpIn, UpOut};
    use OptionKind::{Call, Put};
    [
        (DownOut, 90.0, Call, 95.0, 0.0, 6.830117734243802),
        (DownOut, 90.0, Call, 95.0, 1.5, 7.282254631241446),
        (DownOut, 90.0, Call, 105.0, 0.0, 2.142055610205966),
        (DownOut, 90.0, Call, 105.0, 1.5, 2.5941925072036094),
        (DownOut, 90.0, Put, 95.0, 0.0, 0.1169697192413596),
        (DownOut, 90.0, Put, 95.0, 1.5, 0.5691066162390032),
        (DownOut, 90.0, Put, 105.0, 0.0, 2.3929747704812936),
        (DownOut, 90.0, Put, 105.0, 1.5, 2.845111667478937),
        (DownIn, 90.0, Call, 95.0, 0.0, 0.23500620155212912),
        (DownIn, 90.0, Call, 95.0, 1.5, 1.2796162778437967),
        (DownIn, 90.0, Call, 105.0, 0.0, 0.01621124870833516),
        (DownIn, 90.0, Call, 105.0, 1.5, 1.060821325000003),
        (DownIn, 90.0, Put, 95.0, 0.0, 1.709003683565802),
        (DownIn, 90.0, Put, 95.0, 1.5, 2.75361375985747),
        (DownIn, 90.0, Put, 105.0, 0.0, 4.500967815129616),
        (DownIn, 90.0, Put, 105.0, 1.5, 5.545577891421284),
        (UpOut, 115.0, Call, 95.0, 0.0, 3.889322158964661),
        (UpOut, 115.0, Call, 95.0, 1.5, 4.126375516992108),
        (UpOut, 115.0, Call, 105.0, 0.0, 0.5249259970512363),
        (UpOut, 115.0, Call, 105.0, 1.5, 0.7619793550786836),
        (UpOut, 115.0, Put, 95.0, 0.0, 1.8247374415341489),
        (UpOut, 115.0, Put, 95.0, 1.5, 2.0617907995615963),
        (UpOut, 115.0, Put, 105.0, 0.0, 6.8562701744065215),
        (UpOut, 115.0, Put, 105.0, 1.5, 7.093323532433969),
        (UpIn, 115.0, Call, 95.0, 0.0, 3.17580177683127),
        (UpIn, 115.0, Call, 95.0, 1.5, 4.435191111049141),
        (UpIn, 115.0, Call, 105.0, 0.0, 1.6333408618630645),
        (UpIn, 115.0, Call, 105.0, 1.5, 2.892730196080936),
        (UpIn, 115.0, Put, 95.0, 0.0, 0.0012359612730127973),
        (UpIn, 115.0, Put, 95.0, 1.5, 1.2606252954908845),
        (UpIn, 115.0, Put, 105.0, 0.0, 0.03767241120438871),
        (UpIn, 115.0, Put, 105.0, 1.5, 1.2970617454222604),
    ]
};

#[test]
fn every_branch_matches_reference() {
    let m = market(100.0);
    for (barrier, level, kind, strike, rebate, expected) in REFERENCE {
        let o = option(kind, strike)
            .with_barrier(barrier, level, rebate)
            .expect("well formed");
        let got = npv(&o, &m).unwrap();
        assert!(
            (got - expected).abs() < 1e-10,
            "{barrier:?} {level} {kind:?} {strike} {rebate}: {got} against {expected}"
        );
    }
}

#[test]
fn in_and_out_sum_to_the_vanilla() {
    let m = market(100.0);
    for kind in [OptionKind::Call, OptionKind::Put] {
        for (down, up, level) in [
            (BarrierKind::DownIn, BarrierKind::DownOut, 90.0),
            (BarrierKind::UpIn, BarrierKind::UpOut, 115.0),
        ] {
            let vanilla = npv(&option(kind, 100.0), &m).unwrap();
            let parts: f64 = [down, up]
                .into_iter()
                .map(|b| {
                    npv(
                        &option(kind, 100.0).with_barrier(b, level, 0.0).unwrap(),
                        &m,
                    )
                    .unwrap()
                })
                .sum();
            assert!(
                (parts - vanilla).abs() < 1e-12,
                "{kind:?} {level}: {parts} against {vanilla}"
            );
        }
    }
}

#[test]
fn what_it_cannot_price_is_refused() {
    let down_out = option(OptionKind::Call, 100.0)
        .with_barrier(BarrierKind::DownOut, 90.0, 0.0)
        .unwrap();
    assert!(npv(&down_out, &market(89.0)).is_err());
    assert!(npv(&down_out, &market(90.0)).is_err());
    for (level, rebate) in [(0.0, 0.0), (90.0, -1.0), (f64::NAN, 0.0)] {
        assert_eq!(
            option(OptionKind::Call, 100.0).with_barrier(BarrierKind::UpIn, level, rebate),
            Err(EquityOptionError::MalformedBarrier)
        );
    }
}

#[test]
fn the_delta_is_exact_where_reference_must_bump() {
    let o = option(OptionKind::Call, 100.0)
        .with_barrier(BarrierKind::DownOut, 90.0, 1.5)
        .unwrap();
    let book = Book::new()
        .with(Trade::new(
            "B",
            AnyInstrument::EquityOption(Box::new(o.clone())),
            1.0,
        ))
        .reporting_in(usd());
    let (_, risk) = book.risk_on(&market(100.0)).expect("risks");
    let delta = risk
        .entries()
        .iter()
        .find(|e| axis_of(&e.id) == Some(RiskAxis::Equity))
        .expect("a spot delta")
        .value;
    let h = 1e-4;
    let bumped =
        (npv(&o, &market(100.0 + h)).unwrap() - npv(&o, &market(100.0 - h)).unwrap()) / (2.0 * h);
    assert!((delta - bumped).abs() < 1e-7, "{delta} against {bumped}");
}

/// The same terms on an Act/360 rate and
/// vol: the European call, 4.155543462156205, and the up-and-in call at 120
/// with a rebate of 30, 29.24999528163375 — the recorded figures.
#[test]
fn the_options_on_an_act_360_rate_and_vol() {
    use helixrs::DayCountFraction;
    let today = d(2014, 10, 8);
    let pillar = d(2030, 1, 1);
    let days = f64::from((pillar - today).get_days());
    let curve = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(today, &[(pillar, (-0.01 * days / 360.0).exp())])
            .expect("flat"),
    );
    let surface = FutureOptionVolSurface::flat(today, 0.20, VolConvention::Lognormal)
        .expect("flat")
        .with_day_count(DayCountFraction::Act360);
    assert_eq!(surface.day_count(), DayCountFraction::Act360);
    let m = MarketContext::new(today)
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(curve))
        .with_equity_spot(NAME, 100.0)
        .expect("a spot")
        .with_equity_vols(NAME, surface);
    let call = option(OptionKind::Call, 100.0);
    assert!((npv(&call, &m).unwrap() - 4.155543462156205).abs() < 1e-12);
    let up_in = call.with_barrier(BarrierKind::UpIn, 120.0, 30.0).unwrap();
    assert!((npv(&up_in, &m).unwrap() - 29.24999528163375).abs() < 1e-11);
}

/// Each way a barrier option's carry terms can be wrong is its own variant
/// and its own message.
#[test]
fn each_invalid_carry_term_is_refused_by_its_own_cause() {
    use helixrs::EquityOptionError;

    let barrier = || {
        option(OptionKind::Call, 100.0)
            .with_barrier(BarrierKind::UpOut, 140.0, 0.0)
            .unwrap()
    };
    let expiry = barrier().expiry;
    let late = expiry.tomorrow().expect("a day after expiry");
    let cases = [
        (
            option(OptionKind::Call, 100.0)
                .with_barrier_carry(0.01, vec![], 200)
                .unwrap_err(),
            EquityOptionError::CarryWithoutBarrier,
            "no barrier",
        ),
        (
            barrier()
                .with_barrier_carry(f64::NAN, vec![], 200)
                .unwrap_err(),
            EquityOptionError::CarryYield,
            "yield must be finite",
        ),
        (
            barrier().with_barrier_carry(0.01, vec![], 8).unwrap_err(),
            EquityOptionError::CarryGrid { grid: 8 },
            "not 8",
        ),
        (
            barrier()
                .with_barrier_carry(0.01, vec![(late, 1.0)], 200)
                .unwrap_err(),
            EquityOptionError::DividendAfterExpiry { date: late, expiry },
            "falls after",
        ),
        (
            barrier()
                .with_barrier_carry(0.01, vec![(expiry, -1.0)], 200)
                .unwrap_err(),
            EquityOptionError::DividendNotPositive,
            "positive amount",
        ),
    ];
    for (error, expected, message) in cases {
        assert_eq!(error, expected);
        assert!(error.to_string().contains(message), "{error}");
    }
}
