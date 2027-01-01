"""The Python crossing of Dupire local volatility. The core's own tests hold the
rest (`crates/helixrs/tests/local_vol.rs`). Every surface is synthetic."""

import datetime as dt

import pytest

from helixio import vols

NOW = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
HOUR = dt.timedelta(hours=1)
YEAR_HOURS = 365 * 24
GRID = [0.05 * i for i in range(-20, 21)]


def flat_surface(vol=0.5, hours=(168, 336, 720)):
    slices = []
    for h in hours:
        expiry = NOW + h * HOUR
        svi = vols.SviParameters(vol * vol * h / YEAR_HOURS, 0.0, 0.0, 0.0, 1.0)
        slices.append(vols.ListedVolSlice(expiry, NOW, 100_000.0 + h, svi, discount=1.0))
    return vols.ListedVolSurface("BTC", slices, quote="USDC")


def test_a_flat_surface_reads_back_its_volatility():
    s = flat_surface()
    for h in (200, 336, 900):
        for strike in (70_000.0, 100_000.0, 130_000.0):
            assert vols.local_vol(s, NOW + h * HOUR, strike) == pytest.approx(0.5, abs=1e-9)
    assert len(vols.local_vol_regions(s, GRID)) == 0


def test_a_calendar_fall_is_listed_and_refused():
    smile = lambda vol, h: vols.SviParameters(vol * vol * h / YEAR_HOURS, 0.0, 0.0, 0.0, 1.0)
    s = vols.ListedVolSurface(
        "BTC",
        [
            vols.ListedVolSlice(NOW + 168 * HOUR, NOW, 100_000.0, smile(0.9, 168), discount=1.0),
            vols.ListedVolSlice(NOW + 336 * HOUR, NOW, 100_000.0, smile(0.5, 336), discount=1.0),
        ],
        quote="USDC",
    )
    found = vols.local_vol_regions(s, GRID).to_dict()
    assert len(found["issue"]) > 0
    assert set(found["issue"]) == {"calendar"}
    assert all(a < 0 for a in found["amount"])
    with pytest.raises(ValueError, match="calendar failure"):
        vols.local_vol(s, NOW + 250 * HOUR, 100_000.0)


def test_refused_questions_are_value_errors():
    s = flat_surface()
    with pytest.raises(ValueError):
        vols.local_vol(s, NOW + 168 * HOUR, -1.0)
    with pytest.raises(ValueError):
        vols.local_vol(s, NOW, 100_000.0)
