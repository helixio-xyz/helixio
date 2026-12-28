"""Replay a synthetic BTC-USD index across midnight UTC.

Trading continues through Saturday. A correction to Friday's last sample
becomes visible seven seconds later. Age runs from observation to sample,
so the correction never makes the data fresher.

Run (from examples/python)
    python -m workflows.replay_intraday_fixings
    cargo run -p helixio-examples --example workflows-replay_intraday_fixings
"""

from datetime import UTC, datetime, timedelta

import helixio as hlx

# --- 1. Keep both versions of the index ---
start = datetime(2026, 12, 25, 23, 59, 58, tzinfo=UTC)
history = hlx.IntradayFixings([
    hlx.IntradayFixing(
        "BTC-USD index", source="oracle", effective_at=start,
        published_at=start + timedelta(seconds=delay), revision=revision, value=value,
    )
    for delay, revision, value in [(1, 0, 100.0), (7, 1, 102.0)]
])

# --- 2. Replay Saturday's sample before and after the correction ---
sample = start + timedelta(seconds=3)
for seconds in [6, 7, 6]:
    fixing = history.at(sample, cutoff=start + timedelta(seconds=seconds),
                        max_age=timedelta(seconds=3))
    assert fixing is not None
    print(f"Revision {fixing.revision}, index {fixing.value:.2f}")
