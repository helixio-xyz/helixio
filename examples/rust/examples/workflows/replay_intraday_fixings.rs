//! Replay a synthetic BTC-USD index across midnight UTC.
//! Trading continues through Saturday. Carry the index for three seconds.
//!
//! Run: cargo run -p helixio-examples --example workflows-replay_intraday_fixings

use helixrs::{IntradayFixing, IntradayFixings, Result};
use jiff::{SignedDuration, Timestamp};

fn main() -> Result<()> {
    // --- 1. Keep both versions of the index ---
    let start: Timestamp = "2026-12-25T23:59:58Z".parse().expect("a UTC instant");
    let at = |seconds| start + SignedDuration::from_secs(seconds);
    let index = |delay, revision, value| IntradayFixing {
        series: "BTC-USD index".into(),
        source: "oracle".into(),
        effective_at: start,
        published_at: at(delay),
        revision,
        value,
        confidence: None,
    };
    let history = IntradayFixings::new(vec![index(1, 0, 100.), index(7, 1, 102.)])?;

    // --- 2. Replay Saturday's sample before and after the correction ---
    let max_age = Some(SignedDuration::from_secs(3));
    for seconds in [6, 7, 6] {
        let fixing = history
            .at(at(3), at(seconds), max_age, false)?
            .expect("strict lookup");
        println!("Revision {}, index {:.2}", fixing.revision, fixing.value);
    }
    Ok(())
}
