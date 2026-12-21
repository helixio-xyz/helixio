//! `credit_quotes(ENTITY)`: a scenario leg that moves the CDS quotes a
//! survival curve was calibrated from and solves the curve again, in the
//! family it was solved in.
//!
//! The fixture is the survival ladder's: trade date 2026-05-21, flat 3%
//! discount, 40% recovery, eight standard contracts quoted at the fair
//! spreads of a known rising curve. The reference for every shape is the
//! ladder calibrated by hand from the moved quotes; the first order is the
//! par ladder's.

use crate::common::credit::{cid, discount, trade_date};
use crate::common::usd;
use std::sync::Arc;

use helixrs::curves::survival::IsdaSurvival;
use helixrs::market::store::PinnedSurvival;
use helixrs::statics::templates::credit::cds_standard;
use jiff::civil::Date;

use helixrs::{
    Aggregation, AnyInstrument, Basis, Book, CalibrationInstrument, CollateralSpec,
    CreditDefaultSwap, DayCountFraction, FixingStore, FxRates, MarketContext, Priceable,
    PricingRiskFactors, RiskAxis, RiskFrame, Scale, Scenario, ScenarioError, Selector, Shift,
    ShiftType, Survival, Trade, calibrate_survival_density_on, calibrate_survival_on, npv_under,
};

const NOTIONAL: f64 = 10_000_000.0;
const ENTITY: &str = "ACME";
const RECOVERY: f64 = 0.40;
const HAZARDS: [f64; 8] = [0.008, 0.010, 0.013, 0.017, 0.022, 0.028, 0.030, 0.030];

#[derive(Clone, Copy, Debug)]
enum Family {
    Hazard,
    Density,
}
const FAMILIES: [Family; 2] = [Family::Hazard, Family::Density];

fn standard(tenor: u32, coupon: f64) -> CreditDefaultSwap {
    CreditDefaultSwap::standard(
        &cds_standard(),
        trade_date(),
        ENTITY,
        usd(),
        tenor,
        NOTIONAL,
    )
    .with_coupon(coupon)
    .build()
    .expect("a standard contract")
}
fn tenor(i: usize) -> u32 {
    u32::try_from(i).expect("eight tenors") + 1
}
fn known() -> IsdaSurvival {
    let segments: Vec<(Date, f64)> = (0..8)
        .map(|i| (standard(tenor(i), 0.01).maturity(), HAZARDS[i]))
        .collect();
    IsdaSurvival::new(trade_date(), &segments, DayCountFraction::Act365Fixed).expect("curve")
}
fn market_with(curve: impl Into<PinnedSurvival>) -> MarketContext {
    MarketContext::new(trade_date())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount()))
        .with_credit_curve(cid(ENTITY), curve, Some(RECOVERY))
}
fn npv(product: &CreditDefaultSwap, market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.npv(&resolved).expect("prices")
}
fn par(product: &CreditDefaultSwap, market: &MarketContext) -> f64 {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&product.risk_factors().expect("declares"))
        .expect("resolves");
    product.par_rate(&resolved).expect("prices")
}
fn fair_spreads() -> Vec<f64> {
    let m = market_with(Survival::Isda(known()));
    (0..8).map(|i| par(&standard(tenor(i), 0.01), &m)).collect()
}
fn ladder(quotes: &[f64]) -> Vec<CalibrationInstrument> {
    quotes
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let cds = standard(tenor(i), *q);
            CalibrationInstrument::par(cds.maturity(), AnyInstrument::Cds(cds), *q)
        })
        .collect()
}
fn pinned(family: Family, calibration_instruments: &[CalibrationInstrument]) -> PinnedSurvival {
    let (fixings, fx) = (FixingStore::new(), FxRates::new());
    let args = (trade_date(), discount());
    match family {
        Family::Hazard => calibrate_survival_on(
            &helixrs::MarketContext::new(args.0)
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            calibration_instruments,
            &args.1,
            Some(RECOVERY),
            DayCountFraction::Act365Fixed,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves")
        .into(),
        Family::Density => calibrate_survival_density_on(
            &helixrs::MarketContext::new(args.0)
                .with_fixings(fixings.clone())
                .with_fx_rates(fx.clone()),
            calibration_instruments,
            &args.1,
            Some(RECOVERY),
            DayCountFraction::Act365Fixed,
            &helixrs::CalibrationOptions::default(),
        )
        .expect("solves in density")
        .into(),
    }
}
fn calibrated(family: Family, quotes: &[f64]) -> MarketContext {
    market_with(pinned(family, &ladder(quotes)))
}
fn parameters(market: &MarketContext) -> Vec<f64> {
    market.lift::<f64>().parameters().to_vec()
}
/// A five-year protection buyer at 100bp and a seven-year seller at 150bp.
fn book() -> Book {
    Book::new()
        .with(Trade::new(
            "cds-5y",
            AnyInstrument::Cds(standard(5, 0.01)),
            1.0,
        ))
        .with(Trade::new(
            "cds-7y",
            AnyInstrument::Cds(standard(7, 0.015)),
            -0.5,
        ))
}
fn value(market: &MarketContext) -> f64 {
    book().risk_on(market).expect("prices").0
}
fn leg(shift: Shift) -> Scenario {
    Scenario::new("cds quotes").with(Selector::credit_quotes(cid(ENTITY)), shift)
}

#[test]
fn a_parallel_quote_shift_is_the_calibration_from_moved_quotes() {
    let quotes = fair_spreads();
    for family in FAMILIES {
        let base = calibrated(family, &quotes);
        let shocked = base
            .under(&leg(Shift::Parallel(0.0010)))
            .expect("re-solves");
        let moved: Vec<f64> = quotes.iter().map(|q| q + 0.0010).collect();
        let by_hand = calibrated(family, &moved);
        assert_eq!(
            parameters(&shocked),
            parameters(&by_hand),
            "{family:?}: the leg re-solves the moved ladder bit for bit"
        );
        let scenario = leg(Shift::Parallel(0.0010));
        assert_eq!(
            npv_under(&book(), &base, &scenario).expect("values"),
            value(&by_hand)
        );
        assert!(
            shocked.survival_refit(&cid(ENTITY)).is_some(),
            "{family:?}: the re-solved curve pins with its own refit"
        );
        assert_eq!(
            shocked
                .survival_refit(&cid(ENTITY))
                .expect("a refit")
                .quotes(),
            moved
        );
        assert!(
            value(&shocked) > value(&base),
            "{family:?}: wider spreads favour the net protection buyer"
        );
    }
}

#[test]
fn a_zero_shift_is_the_identity_and_keeps_the_layout() {
    let quotes = fair_spreads();
    for family in FAMILIES {
        let base = calibrated(family, &quotes);
        let shocked = base.under(&leg(Shift::Parallel(0.0))).expect("re-solves");
        let (v0, v1) = (value(&base), value(&shocked));
        assert!(
            (v0 - v1).abs() <= 1e-10 * v0.abs().max(1.0),
            "{family:?}: {v0} vs {v1}"
        );
        let ids = |m: &MarketContext| {
            let lifted = m.lift::<f64>();
            m.view(&lifted).expect("layout").input_ids()
        };
        assert_eq!(ids(&base), ids(&shocked), "{family:?}");
        // The base is untouched.
        assert_eq!(value(&base), v0);
    }
}

#[test]
fn a_small_shift_is_the_par_ladder_first_order() {
    let quotes = fair_spreads();
    for family in FAMILIES {
        let base = calibrated(family, &quotes);
        let (npv0, risk) = book().risk_on(&base).expect("prices");
        let total = RiskFrame::new(&risk, npv0, &base)
            .read(
                RiskAxis::Credit,
                Basis::Par,
                Aggregation::Total,
                Scale::Unit,
            )
            .expect("a par reading")[0]
            .1;
        let at = |h: f64| npv_under(&book(), &base, &leg(Shift::Parallel(h))).expect("values");
        let h = 1e-5;
        let central = (at(h) - at(-h)) / (2.0 * h);
        assert!(
            (central - total).abs() <= 1e-6 * total.abs(),
            "{family:?}: central {central} vs par total {total}"
        );
        // One-sided, the gap is first order in h: it halves with h.
        let gap = |h: f64| (at(h) - npv0) / h - total;
        let (g1, g2) = (gap(1e-3), gap(5e-4));
        assert!(
            (g1 / g2 - 2.0).abs() < 0.05,
            "{family:?}: the one-sided gap {g1} then {g2} is not O(h)"
        );
    }
}

#[test]
fn a_bucket_moves_only_its_calibration_instrument() {
    let quotes = fair_spreads();
    let five = standard(5, 0.01).maturity();
    for family in FAMILIES {
        let base = calibrated(family, &quotes);
        let shocked = base
            .under(&leg(Shift::Bucket {
                from: five - jiff::Span::new().days(10),
                to: five + jiff::Span::new().days(10),
                shift: 0.0005,
            }))
            .expect("re-solves");
        let mut moved = quotes.clone();
        moved[4] += 0.0005;
        assert_eq!(
            parameters(&shocked),
            parameters(&calibrated(family, &moved)),
            "{family:?}"
        );
        let refit = shocked.survival_refit(&cid(ENTITY)).expect("a refit");
        for (i, (after, before)) in refit.quotes().iter().zip(&quotes).enumerate() {
            if i == 4 {
                assert_eq!(*after, before + 0.0005);
            } else {
                assert_eq!(
                    after, before,
                    "calibration instrument {i} is outside the bucket"
                );
            }
        }
    }
}

#[test]
fn a_slope_moves_each_calibration_instrument_by_its_pillar_years() {
    let quotes = fair_spreads();
    let calibration_instruments = ladder(&quotes);
    let moved: Vec<f64> = calibration_instruments
        .iter()
        .map(|r| {
            let tau = DayCountFraction::Act365Fixed.year_fraction(trade_date(), r.pillar);
            r.quote + 0.0002_f64.mul_add(tau - 5.0, 0.0)
        })
        .collect();
    for family in FAMILIES {
        let base = calibrated(family, &quotes);
        let shocked = base
            .under(&leg(Shift::Slope {
                level: 0.0,
                per_year: 0.0002,
                pivot_years: 5.0,
            }))
            .expect("re-solves");
        assert_eq!(
            parameters(&shocked),
            parameters(&calibrated(family, &moved)),
            "{family:?}: a steepener"
        );
    }
}

#[test]
fn a_relative_leg_scales_every_quote() {
    let quotes = fair_spreads();
    for family in FAMILIES {
        let base = calibrated(family, &quotes);
        let shocked = base
            .under(&Scenario::new("wider by half").with_shift_type(
                Selector::credit_quotes(cid(ENTITY)),
                Shift::Parallel(0.5),
                ShiftType::Relative,
            ))
            .expect("re-solves");
        let moved: Vec<f64> = quotes.iter().map(|q| q * 1.5).collect();
        assert_eq!(
            parameters(&shocked),
            parameters(&calibrated(family, &moved)),
            "{family:?}"
        );
    }
}

#[test]
fn an_upfront_calibration_instrument_moves_its_upfront() {
    // The five-year calibration instrument quoted as an upfront on a 100bp contract.
    let quotes = fair_spreads();
    let fair = market_with(Survival::Isda(known()));
    let contract = standard(5, 0.01);
    let bare = npv(&contract, &fair);
    let upfront = bare / (bare - npv(&contract.clone().with_upfront(1.0), &fair));
    let calibration_instruments = |upfront: f64| {
        let mut calibration_instruments = ladder(&quotes);
        calibration_instruments[4] = CalibrationInstrument::upfront(
            contract.maturity(),
            AnyInstrument::Cds(contract.clone().with_upfront(upfront)),
            upfront,
        );
        calibration_instruments
    };
    for family in FAMILIES {
        let base = market_with(pinned(family, &calibration_instruments(upfront)));
        let shocked = base
            .under(&leg(Shift::Bucket {
                from: contract.maturity(),
                to: contract.maturity(),
                shift: 0.001,
            }))
            .expect("re-solves");
        let by_hand = market_with(pinned(family, &calibration_instruments(upfront + 0.001)));
        assert_eq!(parameters(&shocked), parameters(&by_hand), "{family:?}");
    }
}

#[test]
fn a_curve_with_no_ladder_is_refused_by_name() {
    let bare = market_with(Survival::Isda(known()));
    let err = bare
        .under(&leg(Shift::Parallel(0.001)))
        .expect_err("no quotes to move");
    assert!(
        matches!(&err, ScenarioError::NoQuotes { selector } if selector == "credit_quotes(ACME/SeniorUnSec/XR14/USD)"),
        "{err:?}"
    );
    assert!(
        err.to_string()
            .contains("credit_quotes(ACME/SeniorUnSec/XR14/USD)"),
        "{err}"
    );
    assert!(err.to_string().contains("no ladder"), "{err}");
}

#[test]
fn a_ladder_that_does_not_solve_is_refused_naming_the_leg() {
    let base = calibrated(Family::Hazard, &fair_spreads());
    // The 2Y spread pushed below what the 1Y implies: no non-negative hazard.
    let two = standard(2, 0.01).maturity();
    let err = base
        .under(&leg(Shift::Bucket {
            from: two,
            to: two,
            shift: -0.005,
        }))
        .expect_err("does not solve");
    assert!(
        matches!(&err, ScenarioError::Refit { selector, .. } if selector == "credit_quotes(ACME/SeniorUnSec/XR14/USD)"),
        "{err:?}"
    );
}

#[test]
fn a_market_without_the_entity_is_carried_through() {
    let base = calibrated(Family::Hazard, &fair_spreads());
    let shocked = base
        .under(&Scenario::new("other name").with(
            Selector::credit_quotes("OTHER/SeniorUnSec/XR14/USD".parse().unwrap()),
            Shift::Parallel(0.01),
        ))
        .expect("nothing to move");
    assert_eq!(parameters(&shocked), parameters(&base));
}

#[test]
fn the_selector_spells_and_parses() {
    let selector: Selector = "credit_quotes(ACME/SeniorUnSec/XR14/USD)"
        .parse()
        .expect("parses");
    assert_eq!(selector, Selector::credit_quotes(cid(ENTITY)));
    assert_eq!(
        selector.to_string(),
        "credit_quotes(ACME/SeniorUnSec/XR14/USD)"
    );
    assert_eq!(
        " credit_quotes( ACME/SeniorUnSec/XR14/USD ) "
            .parse::<Selector>()
            .expect("trims"),
        selector
    );
    let err = "credit_quotes()"
        .parse::<Selector>()
        .expect_err("no entity");
    assert!(err.to_string().contains("credit_quotes(IDENTITY)"), "{err}");
    // The hazard selector is unchanged.
    assert_ne!(
        "credit(ACME/SeniorUnSec/XR14/USD)"
            .parse::<Selector>()
            .expect("a curve"),
        selector
    );
}

/// A credit ladder handed over as maturities alone still says which tenor
/// each calibration instrument was quoted at, and the bucketed reading reports on those tenors:
/// one row per quoted tenor, the risk on the tenors the contracts cross.
#[test]
fn credit_buckets_are_the_tenors_the_curve_was_quoted_at() {
    let market = calibrated(Family::Hazard, &fair_spreads());
    let (_, risk) = book().risk_on(&market).expect("prices");
    let frame = RiskFrame::new(&risk, 0.0, &market);
    let read = |basis, aggregation| {
        frame
            .read(RiskAxis::Credit, basis, aggregation, Scale::Bp)
            .expect("a reading")
    };
    let quoted: Vec<String> = (1..=8).map(|years| format!("{years}Y")).collect();
    for basis in [Basis::Zero, Basis::Par] {
        let buckets = read(basis, Aggregation::Bucketed);
        let labels: Vec<String> = buckets.iter().map(|(l, _)| l.to_string()).collect();
        assert_eq!(
            labels, quoted,
            "{basis}: one bucket per quoted tenor, in order"
        );
        assert!(
            buckets
                .iter()
                .all(|(l, _)| matches!(l, helixrs::Label::Quoted(_))),
            "{basis}"
        );
        let total = read(basis, Aggregation::Total)[0].1;
        let summed: f64 = buckets.iter().map(|(_, v)| v).sum();
        assert!(
            (summed - total).abs() <= 1e-9 * total.abs().max(1.0),
            "{basis}: buckets sum to {summed}, total is {total}"
        );
        // The longest contract is the seven-year: the eight-year bucket is
        // listed, and empty.
        assert!(buckets[7].1.abs() < 1e-6 * total.abs(), "{basis}");
    }
    // Each bucket is its own pillar's row of the ladder: no contribution moved
    // to a neighbour.
    let ladder = read(Basis::Zero, Aggregation::Ladder);
    let buckets = read(Basis::Zero, Aggregation::Bucketed);
    for (label, value) in &ladder {
        let maturity = label.date().expect("a pillar date");
        let at = (0..8)
            .find(|i| standard(tenor(*i), 0.01).maturity() == maturity)
            .expect("a quoted maturity");
        assert!((buckets[at].1 - value).abs() <= 1e-9 * value.abs().max(1.0));
    }
    // And the par ladder's rows read by tenor, as a rates ladder's do.
    let par: Vec<String> = read(Basis::Par, Aggregation::Ladder)
        .iter()
        .map(|(l, _)| l.to_string())
        .collect();
    assert_eq!(par, quoted);
}

/// A calibration instrument that states its own tenor keeps it, and a ladder of maturities on no
/// standard date is quoted at no tenor, so its buckets are the fixed ladder's.
#[test]
fn credit_buckets_fall_back_where_no_tenor_was_quoted() {
    let odd: Vec<CalibrationInstrument> = fair_spreads()
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let cds = standard(tenor(i), *q);
            CalibrationInstrument::par(cds.maturity(), AnyInstrument::Cds(cds), *q)
                .with_label(format!("calibration instrument {i}"))
        })
        .collect();
    let market = market_with(pinned(Family::Hazard, &odd));
    let (_, risk) = book().risk_on(&market).expect("prices");
    let frame = RiskFrame::new(&risk, 0.0, &market);
    let buckets = frame
        .read(
            RiskAxis::Credit,
            Basis::Zero,
            Aggregation::Bucketed,
            Scale::Bp,
        )
        .expect("a reading");
    assert!(
        buckets
            .iter()
            .all(|(l, _)| matches!(l, helixrs::Label::Bucket(_)))
    );
}
