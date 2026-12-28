"""Stubs of the intraday fixings history."""

import datetime

class IntradayFixing:
    """One version of an intraday observation. Both times require a time zone."""

    def __init__(
        self, series: str, *, source: str, effective_at: datetime.datetime,
        published_at: datetime.datetime, revision: int, value: float,
        confidence: float | None = None,
    ) -> None: ...
    @property
    def series(self) -> str:
        """Instrument and measure."""
    @property
    def source(self) -> str:
        """Publisher of this series."""
    @property
    def effective_at(self) -> datetime.datetime:
        """Instant the value describes, in UTC."""
    @property
    def published_at(self) -> datetime.datetime:
        """First public instant of this version, in UTC."""
    @property
    def revision(self) -> int:
        """Version number for this effective time."""
    @property
    def value(self) -> float:
        """Observation in series units."""
    @property
    def confidence(self) -> float | None:
        """Optional confidence in source units."""

class IntradayFixings:
    """Immutable history of one series and source, supplied in any order.
    At a shared instant apply visible fixings, fills in sequence order, then
    option settlement. Duplicate revisions for an effective time are invalid.
    """

    def __init__(self, observations: list[IntradayFixing]) -> None: ...
    def at(
        self, sample: datetime.datetime, *, cutoff: datetime.datetime,
        max_age: datetime.timedelta | None = None, allow_missing: bool = False,
    ) -> IntradayFixing | None:
        """Return the last fixing effective by sample and published by cutoff.
        Both bounds are inclusive. The highest visible revision wins at the
        same effective time. Sample must be at or before cutoff. Age runs from
        effective time to sample, including weekends. Use zero for an exact
        match or None for unlimited carry. With allow_missing, missing or
        stale observations return None instead of raising ValueError.
        """
