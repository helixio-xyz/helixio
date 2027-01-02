"""Exporting the data of volatility and probability charts, in five steps.

What it is
    A desk has fitted a share's volatility surface and draws it with its own
    tools. It takes one table per chart: smiles, a surface, a term structure, a
    fan of prices and a probability curve.

Convention
    Expiries are UTC times and a year is 365 days. Volatilities are lognormal
    decimals. Probabilities are those option prices imply, under the forward
    measure. They carry a risk premium and are not a forecast.

What it shows
    1. a surface of three expiries;
    2. smiles, each over its own strikes, and a grid of shared strikes;
    3. volatility at the forward, by expiry;
    4. the median price and the middle 80% at monthly dates, listed or not;
    5. the density and the probability below each price.

Limitations
    Helixio draws no charts. Each table is a `Records`, which reads into a polars
    or pandas frame with one call.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.export_vol_chart_data
    cargo run -p helixio-examples --example workflows-export_vol_chart_data
"""

import datetime as dt

from helixio import vols


def show(name, table, picked):
    rows = table.to_dict()
    print(f"{name}: {len(table)} rows of {', '.join(table.columns)}")
    for i in picked:
        cells = [f"{column} {rows[column][i]:.4f}" for column in table.columns if column != "expiry"]
        print(f"  {rows['expiry'][i] + ': ' if 'expiry' in rows else ''}{', '.join(cells)}")


# --- 1. The surface --------------------------------------------------------------
now = dt.datetime(2026, 12, 28, 21, tzinfo=dt.timezone.utc)
# Days to expiry, forward, and the SVI parameters a fit returns.
fitted = [
    (30, 251.0, (0.0015, 0.045, -0.45, 0.010, 0.080)),
    (90, 253.0, (0.0050, 0.080, -0.50, 0.020, 0.140)),
    (180, 256.0, (0.0110, 0.110, -0.55, 0.030, 0.200)),
]
slices = [
    vols.ListedVolSlice(now + dt.timedelta(days=days), now, forward, vols.SviParameters(*svi))
    for days, forward, svi in fitted
]
surface = vols.ListedVolSurface("SYN", slices, quote="USD")
print(f"{len(slices)} expiries, {len(surface.arbitrage_records())} arbitrage conditions failed")

# --- 2. Smiles and a surface -----------------------------------------------------
# Plot vol against strike or log_moneyness, one line per expiry.
show("smiles", surface.vol_records(), [0, 50, 100])
# The same strikes at every date make a grid for a heat map or a 3D surface.
strikes = [200.0 + 10.0 * i for i in range(11)]
months = [now + dt.timedelta(days=30 * i) for i in range(1, 7)]
show("surface", surface.vol_records(strikes, months), [0, 65])

# --- 3. The term structure -------------------------------------------------------
show("term structure", surface.term_structure(), [0, 1, 2])

# --- 4. The fan ------------------------------------------------------------------
# One line per probability. Shade between the 10% and the 90% line.
fan = surface.quantile_records([0.1, 0.5, 0.9], months)
show("fan", fan, [0, 1, 2])

# --- 5. The probability curve ----------------------------------------------------
price = surface.distribution(months[2])
curve = price.records(price.prices(101, tail=0.005))
show("probabilities", curve, [0, 50, 100])
rows = curve.to_dict()
assert abs(rows["probability_below"][0] - 0.005) < 1e-9
assert abs(rows["probability_above"][-1] - 0.005) < 1e-9
