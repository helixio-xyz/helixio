"""Use the same weekend correction as the Rust suite."""

from datetime import UTC, datetime, timedelta, timezone

import pytest

import helixio as hlx


def at(seconds):
    return datetime(2026, 12, 25, 23, 59, 58, tzinfo=UTC) + timedelta(seconds=seconds)


def row(effective, published, revision, value, source="oracle"):
    return hlx.IntradayFixing(
        "BTC-USD index", source=source, effective_at=at(effective),
        published_at=at(published), revision=revision, value=value, confidence=0.9,
    )


def test_reprs_identify_the_version_and_summarize_the_history():
    correction = row(0, 7, 2, 102)
    assert repr(correction) == (
        'IntradayFixing("BTC-USD index", source="oracle", effective_at=2026-12-25T23:59:58Z, '
        'published_at=2026-12-26T00:00:05Z, revision=2, value=102)'
    )
    history = hlx.IntradayFixings([correction, row(0, 1, 0, 100)])
    assert repr(history) == 'IntradayFixings("BTC-USD index", source="oracle", observations=2)'
    assert repr(hlx.IntradayFixings([])) == "IntradayFixings(observations=0)"


def test_replay_a_correction_across_midnight_on_saturday():
    history = hlx.IntradayFixings([
        row(0, 7, 2, 102), row(3, 9, 0, 105), row(0, 1, 0, 100), row(0, 7, 1, 101),
    ])
    sample = at(3).astimezone(timezone(timedelta(hours=3)))
    for cutoff, expected in [(6, 100), (7, 102), (6, 100), (9, 105)]:
        assert history.at(sample, cutoff=at(cutoff)).value == expected
    fixing = history.at(at(2), cutoff=at(9))
    assert (fixing.series, fixing.source, fixing.confidence) == ("BTC-USD index", "oracle", 0.9)
    assert (fixing.effective_at, fixing.published_at, fixing.revision) == (at(0), at(7), 2)
    with pytest.raises((ValueError, TypeError)):
        history.at(sample.replace(tzinfo=None), cutoff=at(9))


def test_gap_policy_and_age_boundaries():
    history = hlx.IntradayFixings([row(0, 7, 1, 102)])
    assert history.at(at(3), cutoff=at(7), max_age=timedelta(seconds=3)).value == 102
    assert history.at(at(0), cutoff=at(7), max_age=timedelta()).value == 102
    for cutoff, reason in [(6, "missing"), (7, "stale")]:
        args = dict(cutoff=at(cutoff), max_age=timedelta(seconds=2))
        with pytest.raises(ValueError, match=reason):
            history.at(at(3), **args)
        assert history.at(at(3), allow_missing=True, **args) is None
    with pytest.raises(ValueError, match="sample"):
        history.at(at(8), cutoff=at(7), allow_missing=True)
    with pytest.raises(ValueError, match="max_age"):
        history.at(at(3), cutoff=at(7), max_age=timedelta(seconds=-1), allow_missing=True)


def test_refuse_ambiguous_and_invalid_data():
    for bad in [row(0, 2, 0, 102), row(1, 1, 0, float("nan")), row(1, 1, 0, 100, "other")]:
        with pytest.raises(ValueError):
            hlx.IntradayFixings([row(0, 1, 0, 100), bad])
