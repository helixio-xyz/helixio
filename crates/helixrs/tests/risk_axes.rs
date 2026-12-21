//! Risk classification, ordering and aggregation.
//!
//! Each measure sums only its own risk axis. Check the partition of inputs
//! as well as totals, since a misclassified row can leave a plausible total.

use crate::common::d;
use helixrs::{
    CollateralSpec, Currency, CurrencyPair, CurveId, MarketInputId, RiskAxis, RiskEntry, RiskError,
    RiskVector,
};

use helixrs::market::risk::{axis_of, on_axis};

use helixrs::statics::meetings::{CentralBank, MeetingId};

fn ccy(s: &str) -> Currency {
    s.parse().expect("a currency")
}

fn node(curve: CurveId, index: usize) -> MarketInputId {
    MarketInputId::CurveNode {
        curve,
        node_index: index,
        date: d(2029, 1, 1),
    }
}

/// One input per axis, so a sweep covers the classifier rather than a corner.
fn one_per_axis() -> Vec<(RiskAxis, MarketInputId)> {
    vec![
        (
            RiskAxis::Rate,
            node(CurveId::Discount(CollateralSpec::Currency(ccy("USD"))), 0),
        ),
        (
            RiskAxis::Credit,
            node(
                CurveId::Credit("ACME/SeniorUnSec/XR14/USD".parse().unwrap()),
                0,
            ),
        ),
        (
            RiskAxis::Fx,
            MarketInputId::FxSpot {
                pair: CurrencyPair::new(ccy("EUR"), ccy("USD")),
            },
        ),
        (
            RiskAxis::Inflation,
            node(CurveId::Inflation("USCPI".into()), 0),
        ),
        (
            RiskAxis::SecuritySpread,
            node(CurveId::SecuritySpread("US0000000010".into()), 0),
        ),
        (
            RiskAxis::Repo,
            node(CurveId::Repo("US0000000010".into()), 0),
        ),
        (
            RiskAxis::FxVol,
            MarketInputId::FxVolNode {
                pair: CurrencyPair::new(
                    "EUR".parse().expect("a currency"),
                    "USD".parse().expect("a currency"),
                ),
                expiry: d(2026, 7, 1),
                quote: helixrs::DeltaQuote::Put(0.25),
            },
        ),
        (
            RiskAxis::RateVol,
            MarketInputId::RateVolNode {
                currency: ccy("USD"),
                expiry_bp: 10_000,
                tenor_bp: 50_000,
                spread_bp: None,
            },
        ),
        (
            RiskAxis::Correlation,
            MarketInputId::BaseCorrelationNode {
                index: "CDX.NA.IG.46v1".parse().unwrap(),
                detachment_bp: 300,
            },
        ),
        (
            RiskAxis::Recovery,
            MarketInputId::Recovery {
                credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
            },
        ),
        (
            RiskAxis::CreditVol,
            MarketInputId::CreditVolNode {
                credit: "ACME/SeniorUnSec/XR14/USD".parse().unwrap(),
                expiry_bp: 10_000,
            },
        ),
        (
            RiskAxis::InflationVol,
            MarketInputId::YoyVolNode {
                index: "US-CPI-U".into(),
                expiry_bp: 10_000,
                strike_bp: None,
            },
        ),
        (
            RiskAxis::FuturePrice,
            MarketInputId::FuturePrice {
                contract: "CBOT-ZN-2027-03".parse().unwrap(),
            },
        ),
        (
            RiskAxis::Equity,
            MarketInputId::EquitySpot {
                name: "ACME".into(),
            },
        ),
        (
            RiskAxis::EquityVol,
            MarketInputId::EquityVolNode {
                name: "ACME".into(),
                expiry: None,
                strike_bp: None,
            },
        ),
    ]
}

/// The inputs that deliberately belong to no axis.
fn off_axis() -> Vec<MarketInputId> {
    vec![
        MarketInputId::Fixing {
            index: "USD-SOFR".into(),
            date: d(2026, 1, 2),
        },
        MarketInputId::Exogenous {
            label: "recovery-override".into(),
        },
    ]
}

/// Every axis is reachable. An axis nothing classifies into is a measure that
/// can only ever report zero.
#[test]
fn every_axis_is_reachable() {
    let reachable: Vec<RiskAxis> = one_per_axis().into_iter().map(|(a, _)| a).collect();
    for axis in RiskAxis::ALL {
        assert!(
            reachable.contains(&axis),
            "{axis:?} is declared but nothing classifies into it"
        );
    }
    assert_eq!(
        reachable.len(),
        RiskAxis::ALL.len(),
        "the sweep and the axis set disagree"
    );
}

/// The classifier agrees with itself: `on_axis` is `axis_of`, and each input
/// lands on exactly one axis.
#[test]
fn each_input_lands_on_exactly_one_axis() {
    for (expected, id) in one_per_axis() {
        assert_eq!(axis_of(&id), Some(expected), "{id} misclassified");
        let hits: Vec<RiskAxis> = RiskAxis::ALL
            .into_iter()
            .filter(|a| on_axis(&id, *a))
            .collect();
        assert_eq!(hits, vec![expected], "{id} landed on {hits:?}");
    }
}

/// The off-axis families are exactly the two the module names, and they are on
/// no axis at all — not quietly on the rate axis.
#[test]
fn a_fixing_and_an_exogenous_scalar_belong_to_no_axis() {
    for id in off_axis() {
        assert_eq!(axis_of(&id), None, "{id} was given an axis");
        for axis in RiskAxis::ALL {
            assert!(!on_axis(&id, axis), "{id} leaked onto {axis:?}");
        }
    }
}

/// A measure sums its own axis and nothing else, and the axes
/// partition the vector: the per-axis totals plus the off-axis entries account
/// for every entry exactly once.
///
/// Checking the partition is what catches leakage. A test that only asserted
/// "the rate total is nonzero" would pass while the rate axis quietly swept up
/// the credit rows.
#[test]
fn each_axis_sums_only_its_own_class() {
    let mut entries = Vec::new();
    let mut expected: Vec<(RiskAxis, f64)> = Vec::new();
    // A distinct, recognisable magnitude per axis.
    for (i, (axis, id)) in one_per_axis().into_iter().enumerate() {
        let exponent = i32::try_from(i).expect("a handful of axes") + 1;
        let value = 10.0_f64.powi(exponent);
        entries.push(RiskEntry { id, value });
        expected.push((axis, value));
    }
    // Plus off-axis entries, which no measure may claim.
    let off_total: f64 = 7.0;
    entries.push(RiskEntry {
        id: off_axis()[0].clone(),
        value: off_total,
    });

    let v = RiskVector::new(entries);

    for (axis, value) in &expected {
        assert_eq!(
            v.total_on(*axis),
            *value,
            "{axis:?} summed something that is not its own"
        );
        assert_eq!(
            v.on_axis(*axis).len(),
            1,
            "{axis:?} claimed the wrong count"
        );
    }

    // The partition: every entry counted exactly once across the axes, plus the
    // off-axis remainder.
    let axis_total: f64 = RiskAxis::ALL.iter().map(|a| v.total_on(*a)).sum();
    let vector_total: f64 = v.entries().iter().map(|e| e.value).sum();
    assert_eq!(
        axis_total + off_total,
        vector_total,
        "the axes do not partition the vector"
    );
}

/// The module's headline claim: two curves knotted at the same policy decision
/// report two rows.
///
/// Keyed by the event alone they could not be told apart, and would sum into
/// one.
#[test]
fn two_curves_knotted_at_one_meeting_report_two_rows() {
    let meeting = MeetingId::new(CentralBank::Fed, d(2026, 3, 18));
    let usd_ois = CurveId::Discount(CollateralSpec::Currency(ccy("USD")));
    let sofr = CurveId::Projection("USD-SOFR".into());

    let a = MarketInputId::MeetingNode {
        curve: usd_ois.clone(),
        meeting: meeting.clone(),
    };
    let b = MarketInputId::MeetingNode {
        curve: sofr.clone(),
        meeting,
    };
    assert_ne!(a, b, "the same meeting on two curves collapsed to one key");

    let v = RiskVector::new(vec![
        RiskEntry {
            id: a.clone(),
            value: 100.0,
        },
        RiskEntry {
            id: b.clone(),
            value: 250.0,
        },
    ]);
    assert_eq!(v.len(), 2);
    assert_eq!(v.get(&a), Some(100.0));
    assert_eq!(v.get(&b), Some(250.0));
    assert_eq!(v.on_curve(&usd_ois).len(), 1);
    assert_eq!(v.on_curve(&sofr).len(), 1);
    // Both are rate risk, and the axis total is their sum — merged for the
    // measure, distinct for the ladder.
    assert_eq!(v.total_on(RiskAxis::Rate), 350.0);
}

/// One stored curve pinned in two roles carries two identities, so a collateral
/// move and a forward move stay apart.
#[test]
fn one_curve_in_two_roles_carries_two_identities() {
    let as_discount = node(CurveId::Discount(CollateralSpec::Currency(ccy("USD"))), 3);
    let as_projection = node(CurveId::Projection("USD-SOFR".into()), 3);
    assert_ne!(as_discount, as_projection);
    assert_eq!(axis_of(&as_discount), Some(RiskAxis::Rate));
    assert_eq!(axis_of(&as_projection), Some(RiskAxis::Rate));

    let v = RiskVector::new(vec![
        RiskEntry {
            id: as_discount.clone(),
            value: 11.0,
        },
        RiskEntry {
            id: as_projection.clone(),
            value: 22.0,
        },
    ]);
    assert_eq!(v.get(&as_discount), Some(11.0));
    assert_eq!(v.get(&as_projection), Some(22.0));
}

/// An FX spot owned by an implied curve reports on the **FX** axis, not the
/// axis of the curve that owns it.
///
/// The documented subtlety, and a real leak: a rate ladder that swept it up
/// would report an FX move as a rate move.
#[test]
fn an_implied_curves_fx_spot_is_fx_risk_not_rate_risk() {
    let owner = CurveId::Discount(CollateralSpec::Named("TRY-implied".into()));
    let spot = MarketInputId::CurveFxSpot {
        curve: owner.clone(),
    };
    assert_eq!(axis_of(&spot), Some(RiskAxis::Fx));
    assert!(!on_axis(&spot, RiskAxis::Rate), "FX spot leaked onto rates");

    // It still belongs to its curve for a ladder that walks by curve...
    assert_eq!(spot.curve(), Some(&owner));
    // ...while the rate measure over a vector holding it reads zero from it.
    let v = RiskVector::new(vec![RiskEntry {
        id: spot,
        value: 5_000.0,
    }]);
    assert_eq!(v.total_on(RiskAxis::Rate), 0.0);
    assert_eq!(v.total_on(RiskAxis::Fx), 5_000.0);
    assert_eq!(v.axes(), vec![RiskAxis::Fx]);
}

/// The vector is sorted by key, so two runs of one valuation compare directly.
#[test]
fn the_vector_is_ordered_regardless_of_insertion() {
    let ids: Vec<MarketInputId> = one_per_axis().into_iter().map(|(_, id)| id).collect();
    let forward: Vec<RiskEntry> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| RiskEntry {
            id: id.clone(),
            value: f64::from(u32::try_from(i).expect("a handful of axes")),
        })
        .collect();
    let mut backward = forward.clone();
    backward.reverse();

    let a = RiskVector::new(forward);
    let b = RiskVector::new(backward);
    let keys_a: Vec<&MarketInputId> = a.entries().iter().map(|e| &e.id).collect();
    let keys_b: Vec<&MarketInputId> = b.entries().iter().map(|e| &e.id).collect();
    assert_eq!(keys_a, keys_b, "insertion order reached the vector");
    assert!(keys_a.windows(2).all(|w| w[0] <= w[1]), "not sorted");
}

/// Sparse: an input the valuation was insensitive to is absent, not a zero row.
#[test]
fn an_absent_input_is_absent_rather_than_zero() {
    let present = node(
        CurveId::Credit("ACME/SeniorUnSec/XR14/USD".parse().unwrap()),
        0,
    );
    let missing = node(
        CurveId::Credit("OTHER/SeniorUnSec/XR14/USD".parse().unwrap()),
        0,
    );
    let v = RiskVector::new(vec![RiskEntry {
        id: present.clone(),
        value: 42.0,
    }]);
    assert_eq!(v.get(&present), Some(42.0));
    assert_eq!(v.get(&missing), None, "an absent input reported a value");
    assert_eq!(v.len(), 1);
    assert!(!v.is_empty());
    assert!(RiskVector::default().is_empty());
}

/// Every refusal names what it is about, and none of them is a zero.
#[test]
fn every_refusal_names_its_input() {
    let curve = CurveId::Discount(CollateralSpec::Currency(ccy("USD")));
    let refusals = [
        RiskError::NonDifferentiable {
            curve: curve.clone(),
            reason: "the scheme is non-linear in its ordinates",
        },
        RiskError::Unlifted {
            input: node(curve, 2),
        },
    ];
    for e in refusals {
        let rendered = e.to_string();
        assert!(!rendered.is_empty(), "an unnamed refusal");
        assert!(
            rendered.contains("discount(") || rendered.contains("USD"),
            "the refusal does not name its subject: {rendered}"
        );
    }
}
