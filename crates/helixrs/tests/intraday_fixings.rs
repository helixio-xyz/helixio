use helixrs::{IntradayFixing, IntradayFixingError, IntradayFixings};
use jiff::{SignedDuration, Timestamp};

fn at(seconds: i64) -> Timestamp {
    "2026-12-25T23:59:58Z".parse::<Timestamp>().unwrap() + SignedDuration::from_secs(seconds)
}

fn row(effective: i64, published: i64, revision: u64, value: f64) -> IntradayFixing {
    IntradayFixing {
        series: "BTC-USD index".into(),
        source: "oracle".into(),
        effective_at: at(effective),
        published_at: at(published),
        revision,
        value,
        confidence: Some(0.9),
    }
}

#[test]
fn replay_a_correction_across_midnight_on_saturday() {
    let original = row(0, 1, 0, 100.);
    let correction = row(0, 7, 2, 102.);
    let history = IntradayFixings::new(vec![
        correction.clone(),
        row(3, 9, 0, 105.),
        original.clone(),
        row(0, 7, 1, 101.),
    ])
    .unwrap();
    let read = |sample, cutoff| {
        history
            .at(at(sample), at(cutoff), None, false)
            .unwrap()
            .unwrap()
    };
    assert_eq!(read(3, 6), &original);
    assert_eq!(read(3, 7), &correction);
    assert_eq!(read(3, 6), &original);
    assert_eq!(read(3, 9), &row(3, 9, 0, 105.));
    assert_eq!(read(2, 9), &correction);
}

#[test]
fn age_is_since_effective_time_even_after_correction() {
    let history = IntradayFixings::new(vec![row(0, 7, 1, 102.)]).unwrap();
    let read = |sample, cutoff, age, gaps| {
        history.at(
            at(sample),
            at(cutoff),
            Some(SignedDuration::from_secs(age)),
            gaps,
        )
    };
    assert!(read(3, 7, 3, false).unwrap().is_some());
    assert!(read(0, 7, 0, false).unwrap().is_some());
    assert!(matches!(
        read(3, 7, 2, false),
        Err(IntradayFixingError::Stale { .. })
    ));
    assert_eq!(read(3, 7, 2, true), Ok(None));
    assert_eq!(read(3, 6, 3, false), Err(IntradayFixingError::Missing));
    assert_eq!(read(3, 6, 3, true), Ok(None));
    assert!(read(8, 7, 3, true).is_err());
    assert!(read(3, 7, -1, true).is_err());
}

#[test]
fn ambiguous_or_invalid_history_is_refused() {
    let first = row(0, 1, 0, 100.);
    for bad in [
        row(0, 2, 0, 102.),
        row(1, 1, 0, f64::NAN),
        IntradayFixing {
            source: "other".into(),
            ..row(1, 1, 0, 100.)
        },
        IntradayFixing {
            series: "other".into(),
            ..row(1, 1, 0, 100.)
        },
        IntradayFixing {
            confidence: Some(f64::INFINITY),
            ..row(1, 1, 0, 100.)
        },
    ] {
        assert!(IntradayFixings::new(vec![first.clone(), bad]).is_err());
    }
    assert_eq!(
        IntradayFixings::new(vec![])
            .unwrap()
            .at(at(0), at(0), None, true),
        Ok(None)
    );
}
