"""Dupire local volatility read off a crypto volatility surface, in four steps.

What it is
    A desk has a BTC volatility surface for three expiries. It reads the local
    volatility a Dupire model would need at strikes around the money, checks
    where that reading fails, and then shows the failures on a surface that
    falls in time.

Convention
    Expiries are UTC times and a year is 365 days. Local volatility is a decimal
    per year, read at a strike and expiry from the surface's forward.

What it shows
    1. the surface, one smile per expiry;
    2. local and implied volatility at three strikes on each expiry;
    3. a log-moneyness grid on which the desk surface admits local volatility;
    4. a surface whose total variance falls with time, and where it is refused.

Limitations
    Local volatility is read from the surface's own total variance by central
    differences. It is not a repricer: calibration options are not repriced under
    the local volatility here.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.local_vol_surface
    cargo run -p helixio-examples --example workflows-local_vol_surface
"""

import datetime as dt

from helixio import vols

# --- 1. The surface --------------------------------------------------------------
now = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
YEAR_HOURS = 365 * 24


def smile(vol, hours):
    """A smile whose total variance at the money is vol² over the time left."""
    w = vol * vol * hours / YEAR_HOURS
    s = w**0.5
    b, rho, m, sigma = 0.35 * s, -0.3, 0.2 * s, s
    a = w - b * s * (-rho * 0.2 + 1.04**0.5)
    return vols.SviParameters(a, b, rho, m, sigma)


def surface(terms):
    slices = [
        vols.ListedVolSlice(now + dt.timedelta(hours=hours), now, forward, smile(vol, hours), discount=discount)
        for hours, vol, forward, discount in terms
    ]
    return vols.ListedVolSurface("BTC", slices, quote="USDC")


desk = surface([(24, 0.50, 100_000.0, 0.9999), (168, 0.55, 100_200.0, 0.999), (720, 0.60, 101_000.0, 0.996)])
print(f"{len(desk.slices)} expiries, observed at 08:00 UTC")

# --- 2. Local and implied volatility ----------------------------------------------
# Between the listed expiries, so the reading does not sit on a kink.
for hours in (12, 96, 400):
    expiry = now + dt.timedelta(hours=hours)
    for strike in (95_000.0, 100_000.0, 105_000.0):
        local = vols.local_vol(desk, expiry, strike)
        implied = desk.vol(strike, expiry)
        print(f"{hours:>3}h strike {strike:.0f}: local {local:.4f}, implied {implied:.4f}")

# --- 3. Where local volatility is read -------------------------------------------
grid = [0.05 * i for i in range(-20, 21)]
regions = vols.local_vol_regions(desk, grid)
print(f"desk regions on the grid: {len(regions)}")

# --- 4. A surface that falls in time ----------------------------------------------
falling = surface([(168, 0.90, 100_000.0, 1.0), (336, 0.50, 100_000.0, 1.0)])
found = vols.local_vol_regions(falling, grid).to_dict()
print(f"falling regions on the grid: {len(found['issue'])}, all {', '.join(sorted(set(found['issue'])))}")
print(f"  largest fall {min(found['amount']):.4f} per year in total variance")
try:
    vols.local_vol(falling, now + dt.timedelta(hours=250), 100_000.0)
except ValueError as error:
    print(f"250h at 100,000 refused: {error}")
