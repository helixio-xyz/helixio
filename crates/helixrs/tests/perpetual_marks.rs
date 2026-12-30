//! Impact prices from an order book and perpetual marks rebuilt from
//! observations. Expected figures are worked by hand in the comments. Books,
//! prices and reference marks are synthetic.

use helixrs::{
    BookLevel, BookSide, ClampBound, ImpactNotional, MarkError, MarkObservation, MarkProfile,
    OrderBook, impact_prices, reconcile_marks, reconstruct_mark,
};
use jiff::{SignedDuration, Timestamp};

fn at(minutes: i64) -> Timestamp {
    "2026-12-30T00:00:00Z".parse::<Timestamp>().unwrap() + SignedDuration::from_mins(minutes)
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

fn level(price: f64, quantity: f64) -> BookLevel {
    BookLevel { price, quantity }
}

fn book() -> OrderBook {
    OrderBook {
        time: at(0),
        // Given out of order on purpose: the best prices must be found, not
        // read from the first entry.
        bids: vec![level(99.0, 3.0), level(100.0, 2.0)],
        asks: vec![level(102.0, 4.0), level(101.0, 1.0)],
    }
}

fn profile() -> MarkProfile {
    MarkProfile {
        perp_price: "mid".into(),
        window: SignedDuration::from_mins(30),
        lower_ratio: 0.94,
        upper_ratio: 1.06,
    }
}

fn obs(minutes: i64, perp: f64, spot: f64) -> MarkObservation {
    MarkObservation {
        time: at(minutes),
        perp,
        spot,
    }
}

#[test]
fn contracts_fill_the_best_levels_first() {
    // Bids best first: 2 at 100 then 1 at 99 = 299 over 3 contracts.
    // Asks best first: 1 at 101 then 2 at 102 = 305 over 3 contracts.
    let prices = impact_prices(&book(), ImpactNotional::Contracts(3.0)).unwrap();
    close(prices.impact_bid, 299.0 / 3.0);
    close(prices.impact_ask, 305.0 / 3.0);
    assert_eq!(prices.time, at(0));
}

#[test]
fn quote_notional_averages_price_over_the_contracts_bought() {
    // Selling 300 of quote into the bids: 200 takes 2 at 100, the last 100
    // takes 100/99 at 99. Average = 300 / (2 + 100/99).
    let bid = impact_prices(&book(), ImpactNotional::Quote(300.0)).unwrap();
    close(bid.impact_bid, 300.0 / (2.0 + 100.0 / 99.0));
    // Buying 300 of quote from the asks: 101 takes 1 at 101, the last 199
    // takes 199/102 at 102.
    close(bid.impact_ask, 300.0 / (1.0 + 199.0 / 102.0));
}

#[test]
fn a_side_short_of_the_notional_is_refused_with_what_it_holds() {
    // The bids hold 2 + 3 = 5 contracts.
    let err = impact_prices(&book(), ImpactNotional::Contracts(10.0)).unwrap_err();
    assert_eq!(
        err,
        MarkError::InsufficientDepth {
            side: BookSide::Bid,
            notional: ImpactNotional::Contracts(10.0),
            available: 5.0,
        }
    );
    // The asks hold 1 + 4 = 5 contracts, so the ask side is named when the bids
    // are deep enough.
    let mut deep_bids = book();
    deep_bids.bids.push(level(98.0, 100.0));
    let err = impact_prices(&deep_bids, ImpactNotional::Contracts(10.0)).unwrap_err();
    assert!(matches!(
        err,
        MarkError::InsufficientDepth {
            side: BookSide::Ask,
            available,
            ..
        } if available == 5.0
    ));
}

#[test]
fn a_crossed_or_invalid_book_is_refused() {
    let mut crossed = book();
    crossed.asks[1].price = 100.0;
    assert!(matches!(
        impact_prices(&crossed, ImpactNotional::Contracts(1.0)),
        Err(MarkError::CrossedBook { .. })
    ));
    let mut empty_level = book();
    empty_level.bids[0].quantity = 0.0;
    assert!(matches!(
        impact_prices(&empty_level, ImpactNotional::Contracts(1.0)),
        Err(MarkError::InvalidNumber {
            input: "quantity",
            ..
        })
    ));
    assert!(matches!(
        impact_prices(&book(), ImpactNotional::Quote(-1.0)),
        Err(MarkError::InvalidNumber {
            input: "notional",
            ..
        })
    ));
}

#[test]
fn the_mark_is_spot_plus_the_time_weighted_premium() {
    // Premium held: [0,10) at +1, [10,25) at +0.5, [25,30) at +3.
    // Weighted: 10 + 7.5 + 15 = 32.5, over 30 minutes = 1.0833...
    let series = [
        obs(0, 101.0, 100.0),
        obs(10, 100.5, 100.0),
        obs(25, 103.0, 100.0),
    ];
    let mark = reconstruct_mark(&series, at(30), &profile()).unwrap();
    close(mark.premium, 32.5 / 30.0);
    close(mark.mark, 100.0 + 32.5 / 30.0);
    assert_eq!(mark.clamp, None);
    close(mark.spot, 100.0);
}

#[test]
fn an_observation_at_the_window_start_is_in_force_there() {
    // The observation at 0 is in force at the window start, so it covers all
    // of [0,30); the one at 30 is read at the end and excluded.
    let series = [obs(0, 100.5, 100.0), obs(30, 200.0, 100.0)];
    let mark = reconstruct_mark(&series, at(30), &profile()).unwrap();
    close(mark.premium, 0.5);
}

#[test]
fn the_upper_clamp_is_hit_and_flagged() {
    // Premium +10 on spot 100 gives 110, held to 106.
    let series = [obs(0, 110.0, 100.0)];
    let mark = reconstruct_mark(&series, at(30), &profile()).unwrap();
    close(mark.unclamped, 110.0);
    close(mark.mark, 106.0);
    assert_eq!(mark.clamp, Some(ClampBound::Upper));
}

#[test]
fn the_lower_clamp_is_hit_and_flagged() {
    // Premium -10 on spot 100 gives 90, held to 94.
    let series = [obs(0, 90.0, 100.0)];
    let mark = reconstruct_mark(&series, at(30), &profile()).unwrap();
    close(mark.unclamped, 90.0);
    close(mark.mark, 94.0);
    assert_eq!(mark.clamp, Some(ClampBound::Lower));
}

#[test]
fn a_window_with_no_observation_at_its_start_is_refused() {
    // The first observation is at 10, after the window starts at 0.
    let series = [obs(10, 101.0, 100.0)];
    let err = reconstruct_mark(&series, at(30), &profile()).unwrap_err();
    assert_eq!(
        err,
        MarkError::InsufficientHistory {
            window_start: at(0),
            earliest: Some(at(10)),
        }
    );
}

#[test]
fn no_observation_in_force_at_the_time_is_refused() {
    let series = [obs(10, 101.0, 100.0)];
    assert_eq!(
        reconstruct_mark(&series, at(5), &profile()).unwrap_err(),
        MarkError::NoObservation { at: at(5) }
    );
}

#[test]
fn duplicate_times_and_bad_profiles_are_refused() {
    let series = [obs(0, 101.0, 100.0), obs(0, 102.0, 100.0)];
    assert_eq!(
        reconstruct_mark(&series, at(30), &profile()).unwrap_err(),
        MarkError::DuplicateTime { time: at(0) }
    );
    let mut bad = profile();
    bad.lower_ratio = 1.01;
    assert!(matches!(
        reconstruct_mark(&[obs(0, 101.0, 100.0)], at(30), &bad),
        Err(MarkError::InvalidProfile { .. })
    ));
    let mut unnamed = profile();
    unnamed.perp_price = " ".into();
    assert!(matches!(
        reconstruct_mark(&[obs(0, 101.0, 100.0)], at(30), &unnamed),
        Err(MarkError::InvalidProfile { .. })
    ));
}

#[test]
fn reference_marks_get_a_row_each_and_a_reason_where_none_is_built() {
    let series = [
        obs(0, 101.0, 100.0),
        obs(10, 100.5, 100.0),
        obs(25, 103.0, 100.0),
    ];
    let reference = [(at(30), 101.0), (at(5), 100.0)];
    let rows = reconcile_marks(&series, &profile(), &reference).unwrap();
    assert_eq!(rows.len(), 2);
    close(rows[0].difference().unwrap(), 32.5 / 30.0 - 1.0);
    assert!(rows[1].mark.is_none());
    assert!(matches!(
        rows[1].reason,
        Some(MarkError::InsufficientHistory { .. })
    ));
    assert_eq!(rows[1].difference(), None);
}
