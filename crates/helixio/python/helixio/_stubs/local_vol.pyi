"""Stubs of Dupire local volatility read off a listed volatility surface."""

import datetime

from helixio._core import ListedVolSurface, Records

def local_vol(
    surface: ListedVolSurface,
    expiry: datetime.datetime | str,
    strike: float,
) -> float:
    """Dupire local volatility at `strike` on `expiry`, a decimal per year,
    read off `surface`: the volatility a local-vol model would need there.

    Raises `ValueError` where the surface admits no local volatility at that
    point, as a calendar fall or a butterfly failure; `local_vol_regions` lists
    where. Expiries must be after the surface's time."""

def local_vol_regions(
    surface: ListedVolSurface,
    log_moneyness: list[float],
) -> Records:
    """Every point of `log_moneyness` on each listed expiry of `surface` where
    local volatility cannot be read, as a table of `expiry` (RFC 3339 in UTC),
    `strike`, `log_moneyness`, `issue` (`calendar` or `butterfly`) and `amount`
    (the fall in total variance, or the Dupire denominator). Empty when the grid
    is clear; a region between grid points is not found."""
