//! Named risk measures: the scale a reading is reported in, the preset names a
//! desk asks by, and the report rows they key.
//!
//! The scale is a fifth dimension of a measure and is applied once, in the
//! frame. A preset's default scale follows the route a measure was asked
//! through, never the point it names — so a measure spelled out in full
//! returns the same number whether or not a preset names the same point.

use crate::common::{d, valuation};
use std::collections::BTreeSet;
use std::sync::Arc;

use helixrs::market::store::PinnedCurve;
use helixrs::statics::templates::registry;
use helixrs::trading::presets::{
    CS01, DV01, DV01_BUCKETED, NPV, PAR_DV01, PAR_LADDER, RECOVERY_BUMPED, VEGA_LADDER,
};
use helixrs::{
    Aggregation, AnyTemplate, Basis, Book, CalibrationInstrument, CollateralSpec, Column, Curve,
    CurveId, Label, MarketContext, MarketInputId, Measure, Period, PeriodUnit, Preset,
    QuantityKind, Request, RiskAxis, RiskEntry, RiskError, RiskFrame, RiskVector, Scale, Scales,
    Trade, calibrate_on, report_records, spot_effective_date, swap_builder_on_index,
};

const IDX: &str = "EUR-ESTR";

/// A four-calibration instrument ESTR ladder, calibrated and pinned under both roles with its
/// provenance, so par readings resolve.
fn market() -> MarketContext {
    let (spot_lag, calendar, bdc) =
        match registry::lookup("EUR-ESTR-OIS").expect("a registered template") {
            AnyTemplate::Ois(t) => (t.spot_lag, t.calendar, t.business_day_convention),
            _ => panic!("an OIS template"),
        };
    let spot = spot_effective_date(&calendar, valuation(), spot_lag, bdc);
    let calibration_instruments: Vec<CalibrationInstrument> =
        [(1, 0.0230), (2, 0.0245), (5, 0.0262), (10, 0.0280)]
            .into_iter()
            .map(|(years, quote)| {
                let end = calendar.advance(spot, Period::new(years, PeriodUnit::Year), bdc, false);
                let swap = swap_builder_on_index(spot, end, IDX)
                    .expect("a registered index")
                    .with_fixed_rate(quote)
                    .build()
                    .expect("well specified");
                CalibrationInstrument::par(swap.final_payment_date().expect("dated"), swap, quote)
            })
            .collect();
    let solved = calibrate_on(
        &helixrs::MarketContext::new(valuation()),
        &calibration_instruments,
        &helixrs::CalibrationOptions::default(),
    )
    .expect("solves");
    let curve = Arc::new(Curve::Piecewise(solved.curve.clone()));
    let ladder = Arc::new(solved.provenance.ladder().expect("a ladder").clone());
    let pinned = || {
        PinnedCurve::from(Arc::clone(&curve))
            .with_provenance(Arc::clone(&ladder))
            .expect("a matching ladder")
    };
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency("EUR".parse().unwrap()), pinned())
        .with_projection(IDX, pinned())
}

/// A seven-year receiver, off the ladder's pillars.
fn book() -> Book {
    let swap = swap_builder_on_index(d(2026, 1, 6), d(2033, 1, 6), IDX)
        .expect("a registered index")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.0250)
        .build()
        .expect("well specified");
    Book::new().with(Trade::new("t1", swap, 1.0))
}

fn values(rows: &[helixrs::trading::Row]) -> Vec<f64> {
    rows.iter().map(|r| r.value).collect()
}

// --- the spelling -----------------------------------------------------------

#[test]
fn old_spellings_keep_their_meaning() {
    for spelled in ["delta:rate", "delta:rate:par", "delta:rate:par:ladder"] {
        let m: Measure = spelled.parse().expect("parses");
        assert_eq!(m.scale(), None, "{spelled}");
        assert_eq!(m.to_string(), spelled);
    }
}

#[test]
fn a_custom_factor_round_trips_to_its_bits() {
    for factor in [0.0001, 1e6, 1.0 / 3.0, -2.5, 1e-300] {
        let m = Measure::delta(RiskAxis::Credit).at(Scale::custom(factor).expect("finite"));
        let back: Measure = m.to_string().parse().expect("round trips");
        assert_eq!(back, m, "{m}");
        let Some(Scale::Custom(f)) = back.scale() else {
            panic!("a custom scale")
        };
        assert_eq!(f.value().to_bits(), factor.to_bits());
    }
    assert_eq!(
        "delta:credit:zero:total:x0.0001"
            .parse::<Measure>()
            .unwrap(),
        Measure::delta(RiskAxis::Credit).at(Scale::custom(0.0001).unwrap())
    );
    assert!(Scale::custom(0.0).is_none());
    assert!(Scale::custom(f64::NAN).is_none());
    assert_ne!(Scale::custom(1e6), Scale::custom(1e5));
    let err = "delta:rate:zero:total:furlong"
        .parse::<Measure>()
        .expect_err("not a scale");
    assert!(err.to_string().contains("volpt"), "{err}");
}

#[test]
fn a_preset_name_parses_as_its_measure_and_a_bumped_one_round_trips() {
    assert_eq!(
        "PAR_LADDER".parse::<Measure>().unwrap(),
        PAR_LADDER.measure()
    );
    let bumped = RECOVERY_BUMPED.measure();
    assert_eq!(bumped.to_string(), "RECOVERY_BUMPED");
    assert_eq!("RECOVERY_BUMPED".parse::<Measure>().unwrap(), bumped);
}

/// The rejection lists every vocabulary from its declaration, and the source
/// holds no literal copy of any of them.
#[test]
fn the_rejection_text_is_computed() {
    let msg = "gamma:rate".parse::<Measure>().unwrap_err().to_string();
    for list in [
        RiskAxis::ACCEPTED,
        Basis::ACCEPTED,
        Aggregation::ACCEPTED,
        Scale::ACCEPTED,
        Preset::ACCEPTED,
    ] {
        for spelling in list {
            assert!(msg.contains(spelling), "{spelling} missing from: {msg}");
        }
    }
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/trading/measures.rs"),
    )
    .expect("readable");
    // The measure rejection's own source, not the whole file: a scenario
    // selector's message is a different vocabulary and lists its own set.
    let start = source
        .find("impl std::fmt::Display for MeasureParseError")
        .expect("the rejection's display");
    let end = start + source[start..].find("\n}\n").expect("its end");
    let source = &source[start..end];
    for literal in [
        "rate, credit, fx",
        "zero, par",
        "total, bucketed",
        "unit, bp",
    ] {
        assert!(!source.contains(literal), "a literal list: {literal}");
    }
}

// --- the scale --------------------------------------------------------------

#[test]
fn a_basis_point_reading_is_the_unit_reading_scaled() {
    let market = market();
    let (npv, risk) = book().risk_on(&market).expect("risks");
    let frame = RiskFrame::new(&risk, npv, &market);
    let read = |agg, scale| {
        frame
            .read(RiskAxis::Rate, Basis::Par, agg, scale)
            .expect("a par reading")
    };
    let unit = read(Aggregation::Ladder, Scale::Unit);
    let bp = read(Aggregation::Ladder, Scale::Bp);
    assert_eq!(unit.len(), 4);
    for ((l1, u), (l2, b)) in unit.iter().zip(&bp) {
        assert_eq!(l1, l2);
        assert_eq!(b.to_bits(), (u * 1e-4).to_bits());
    }
    let total = read(Aggregation::Total, Scale::Bp)[0].1;
    let sum: f64 = bp.iter().map(|(_, v)| v).sum();
    assert!(
        (sum - total).abs() <= 1e-9 * total.abs().max(1.0),
        "{sum} vs {total}"
    );
}

#[test]
fn the_books_default_reaches_an_unscaled_measure() {
    let market = market();
    let scaled = book().scaled(Scales::new().with(QuantityKind::Rate, Scale::Bp));
    let rows = scaled
        .report_on(&market, &[Measure::delta(RiskAxis::Rate)])
        .unwrap();
    assert_eq!(rows[0].scale, Scale::Bp);

    // The measure's own scale wins over the book's.
    let rows = scaled.report_on(&market, &[DV01.per(Scale::Unit)]).unwrap();
    assert_eq!(rows[0].scale, Scale::Unit);
}

#[test]
fn a_preset_default_follows_the_route_not_the_point() {
    let market = market();
    let rows = book()
        .report_on(
            &market,
            &[
                Request::from(PAR_LADDER),
                "delta:rate:par:ladder".parse::<Request>().unwrap(),
            ],
        )
        .unwrap();
    let (named, spelled) = rows.split_at(4);
    assert!(named.iter().all(|r| r.scale == Scale::Bp));
    assert!(spelled.iter().all(|r| r.scale == Scale::Unit));
    for (n, s) in named.iter().zip(spelled) {
        assert_eq!(n.value.to_bits(), (s.value * 1e-4).to_bits());
    }
    // A preset asked by its name as a string takes the preset route.
    assert_eq!(
        "PAR_LADDER".parse::<Request>().unwrap(),
        Request::from(PAR_LADDER)
    );
}

#[test]
fn scales_are_values_not_global_state() {
    let market = market();
    let plain = book();
    let scaled = book().scaled(Scales::new().with(QuantityKind::Rate, Scale::Bp));
    let m = [Measure::delta(RiskAxis::Rate)];
    let a = plain.report_on(&market, &m).unwrap()[0].value;
    let b = scaled.report_on(&market, &m).unwrap()[0].value;
    assert_eq!(b.to_bits(), (a * 1e-4).to_bits());
}

// --- the rows ---------------------------------------------------------------

#[test]
fn rows_are_keyed_by_preset_name_and_state_their_scale() {
    let market = market();
    let rows = book()
        .report_on(
            &market,
            &[
                Request::from(PAR_LADDER),
                PAR_LADDER.per(Scale::Unit),
                "delta:rate:zero:bucketed".parse::<Request>().unwrap(),
                Request::from(Measure::delta(RiskAxis::Fx)),
            ],
        )
        .unwrap();
    let records = report_records(&rows);
    let text = |name: &str| -> Vec<String> {
        match &records.iter().find(|(n, _)| *n == name).expect(name).1 {
            Column::Text(v) => v.clone(),
            other => panic!("{name} is {}", other.kind().code()),
        }
    };
    let names = text("measure");
    let scales = text("scale");
    assert_eq!(&names[..4], &["PAR_LADDER"; 4]);
    assert_eq!(&scales[..4], &["bp"; 4]);
    assert_eq!(&names[4..8], &["PAR_LADDER"; 4]);
    assert_eq!(&scales[4..8], &["unit"; 4]);
    let bucketed: BTreeSet<&str> = names[8..names.len() - 1]
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(bucketed, BTreeSet::from(["DV01_BUCKETED"]));
    assert_eq!(names.last().unwrap(), "delta:fx");
    assert_eq!(DV01_BUCKETED.name(), "DV01_BUCKETED");
}

#[test]
fn frame_and_report_agree_at_a_scale() {
    let market = market();
    let book = book();
    let (npv, risk) = book.risk_on(&market).unwrap();
    let framed = RiskFrame::new(&risk, npv, &market)
        .read(RiskAxis::Rate, Basis::Par, Aggregation::Ladder, Scale::Bp)
        .unwrap();
    let reported = book.report_on(&market, &[PAR_LADDER]).unwrap();
    assert_eq!(
        framed.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
        values(&reported)
    );
}

#[test]
fn a_bumped_measure_is_refused_before_the_pass() {
    // A market holding nothing: any pass would fail pricing. The refusal must
    // come first.
    let empty = MarketContext::new(valuation());
    let err = book()
        .report_on(&empty, &[Request::from(NPV), RECOVERY_BUMPED.into()])
        .expect_err("refused");
    assert_eq!(
        err,
        RiskError::NotInOnePass {
            measure: "RECOVERY_BUMPED",
            method: "credit_bumps(\"recovery\")",
        }
    );
    assert!(
        err.to_string().contains("credit_bumps(\"recovery\")"),
        "{err}"
    );
}

#[test]
fn every_risk_pass_preset_on_this_book_reports() {
    let market = market();
    for preset in [NPV, DV01, DV01_BUCKETED, PAR_DV01, PAR_LADDER] {
        book()
            .report_on(&market, &[preset])
            .unwrap_or_else(|e| panic!("{}: {e}", preset.name()));
    }
    let _ = CS01;
}

// --- the labels -------------------------------------------------------------

/// A vol ladder's nodes have no curve and no date; each row is labelled by its
/// node, so no two read the same.
#[test]
fn an_uncurved_ladder_row_is_labelled_by_its_input() {
    let usd = "USD".parse().unwrap();
    let nodes: Vec<MarketInputId> = [(10_000, 50_000), (20_000, 50_000), (50_000, 100_000)]
        .into_iter()
        .map(|(expiry_bp, tenor_bp)| MarketInputId::RateVolNode {
            currency: usd,
            expiry_bp,
            tenor_bp,
            spread_bp: None,
        })
        .collect();
    let risk = RiskVector::new(
        nodes
            .iter()
            .map(|id| RiskEntry {
                id: id.clone(),
                value: 1.0,
            })
            .collect(),
    );
    let market = MarketContext::new(valuation());
    let rows = RiskFrame::new(&risk, 0.0, &market)
        .read(
            RiskAxis::RateVol,
            Basis::Zero,
            Aggregation::Ladder,
            Scale::Unit,
        )
        .unwrap();
    assert_eq!(
        VEGA_LADDER.measure(),
        Measure::Delta {
            axis: RiskAxis::RateVol,
            basis: Basis::Zero,
            aggregation: Aggregation::Ladder,
            scale: None,
        }
    );
    let labels: BTreeSet<String> = rows.iter().map(|(l, _)| l.to_string()).collect();
    assert_eq!(labels.len(), 3, "{labels:?}");
    for ((label, _), id) in rows.iter().zip(&nodes) {
        assert_eq!(label, &Label::Input(id.clone()));
        assert_eq!(label.to_string(), id.to_string());
    }
}

/// One input of every kind, two levels of one parametric curve among them.
fn one_of_every_input() -> Vec<MarketInputId> {
    let usd: helixrs::Currency = "USD".parse().unwrap();
    let eur: helixrs::Currency = "EUR".parse().unwrap();
    let discount = CurveId::Discount(CollateralSpec::Currency(usd));
    let pair = helixrs::CurrencyPair::new(eur, usd);
    vec![
        MarketInputId::CurveNode {
            curve: discount.clone(),
            node_index: 0,
            date: d(2027, 1, 4),
        },
        MarketInputId::MeetingNode {
            curve: CurveId::Projection("USD-SOFR".into()),
            meeting: helixrs::statics::meetings::MeetingId::new(
                helixrs::statics::meetings::CentralBank::Fed,
                d(2026, 3, 19),
            ),
        },
        MarketInputId::TurnNode {
            curve: CurveId::Projection("USD-SOFR".into()),
            date: d(2026, 12, 31),
        },
        MarketInputId::CurveLevel {
            curve: CurveId::Projection("USD-TERM".into()),
            node_index: 0,
        },
        MarketInputId::CurveLevel {
            curve: CurveId::Projection("USD-TERM".into()),
            node_index: 1,
        },
        MarketInputId::CurveFxSpot {
            curve: CurveId::Discount(CollateralSpec::Currency(eur)),
        },
        MarketInputId::FxSpot { pair },
        MarketInputId::Fixing {
            index: "USD-SOFR".into(),
            date: d(2025, 12, 31),
        },
        MarketInputId::Exogenous {
            label: "basis".into(),
        },
        MarketInputId::FxVolNode {
            pair,
            expiry: d(2026, 7, 2),
            quote: helixrs::DeltaQuote::Put(0.25),
        },
        MarketInputId::RateVolNode {
            currency: usd,
            expiry_bp: 10_000,
            tenor_bp: 50_000,
            spread_bp: None,
        },
        MarketInputId::BondYieldVolNode {
            key: "USD".to_owned(),
            expiry_bp: 10_000,
            duration_bp: 70_000,
        },
        MarketInputId::CapVolNode {
            currency: usd,
            expiry_bp: 20_000,
            tenor_bp: 2_500,
            strike_bp: None,
        },
        MarketInputId::CreditVolNode {
            credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            expiry_bp: 10_000,
        },
        MarketInputId::BaseCorrelationNode {
            index: "CDX.NA.IG.46v1".parse().unwrap(),
            detachment_bp: 300,
        },
        MarketInputId::Recovery {
            credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
        },
    ]
}

/// One input of every kind, two levels of one parametric curve among them,
/// read at `Ladder` on every axis: no row is blank and no two rows of an
/// axis read the same — a level carries no date, so a curve-and-date label
/// would print its curve alone for each.
#[test]
fn every_input_kind_is_labelled_apart() {
    let ids = one_of_every_input();
    let risk = RiskVector::new(
        ids.iter()
            .map(|id| RiskEntry {
                id: id.clone(),
                value: 1.0,
            })
            .collect(),
    );
    let market = MarketContext::new(valuation());
    let frame = RiskFrame::new(&risk, 0.0, &market);
    let mut read = 0;
    for axis in RiskAxis::ALL {
        let rows = frame
            .read(axis, Basis::Zero, Aggregation::Ladder, Scale::Unit)
            .unwrap();
        let labels: Vec<String> = rows.iter().map(|(l, _)| l.to_string()).collect();
        assert!(labels.iter().all(|l| !l.is_empty()), "{axis:?}: {labels:?}");
        let distinct: BTreeSet<&String> = labels.iter().collect();
        assert_eq!(distinct.len(), labels.len(), "{axis:?}: {labels:?}");
        read += rows.len();
    }
    // The two levels are told apart, and the records still name their curve.
    let rate = frame
        .read(
            RiskAxis::Rate,
            Basis::Zero,
            Aggregation::Ladder,
            Scale::Unit,
        )
        .unwrap();
    let levels: Vec<&Label> = rate
        .iter()
        .map(|(l, _)| l)
        .filter(|l| l.to_string().contains("level"))
        .collect();
    assert_eq!(levels.len(), 2, "{rate:?}");
    let records = helixrs::reading_records(&rate);
    let curves = records["curve"].text().expect("the curve column");
    let labels = records["label"].text().expect("the label column");
    for (label, curve) in labels.iter().zip(curves) {
        if label.contains("level") {
            assert_eq!(curve, "projection(USD-TERM)");
        }
    }
    assert!(read > 0);
}
