"""Fitting a volatility surface to a crypto option chain, in five steps.

What it is
    A desk has BTC option volatilities for three expiries, the first a day away.
    It fits a surface, reads it by strike and by delta, moves spot, and values an
    option an hour before it expires.

Convention
    Expiries are UTC times and a year is 365 days. Quotes are lognormal
    volatilities, deltas are forward deltas. Raw SVI fits each expiry alone; SSVI
    fits them together under bounds that rule out arbitrage.

What it shows
    1. three chains, each with its own forward, discount factor and time;
    2. both fits side by side, with the errors and the quote set aside;
    3. volatility by strike and delta, listed or between expiries;
    4. a 5% rise in spot, with the smile held by strike and by delta;
    5. Greeks an hour before expiry under each.

Limitations
    Cash-settled European options. The caller supplies forwards and discount
    factors. An average-price settlement window is not modelled.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.fit_listed_vols
    cargo run -p helixio-examples --example workflows-fit_listed_vols
"""

import datetime as dt

from helixio import products, vols

# --- 1. The chains ---------------------------------------------------------------
now = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
day, week, month = (now + dt.timedelta(days=days) for days in (1, 4, 32))


def chain(expiry, forward, discount, strikes, quoted):
    quotes = [(k * 1e3, "put" if k * 1e3 < forward else "call", v) for k, v in zip(strikes, quoted)]
    return vols.OptionChain(expiry, now, forward, quotes, discount=discount)


chains = [
    chain(day, 100_000.0, 0.9999, [90, 94, 96, 98, 100, 102, 104, 106], [0.0, 0.62, 0.565, 0.52, 0.495, 0.5, 0.525, 0.56]),
    chain(week, 100_050.0, 0.9996, [88, 92, 96, 100, 104, 108, 112], [0.66, 0.6, 0.545, 0.505, 0.5, 0.52, 0.55]),
    chain(month, 100_500.0, 0.9965, [70, 80, 90, 100, 110, 120, 140], [0.74, 0.66, 0.585, 0.535, 0.525, 0.54, 0.595]),
]
print(f"{len(chains)} expiries, the first in {(day - now) // dt.timedelta(hours=1)} hours")

# --- 2. The fits -----------------------------------------------------------------
fit = vols.calibrate_listed_vols("BTC", chains, quote="USDC")
rows = fit.parameters().to_dict()
for model, expiry, rms in zip(rows["model"], rows["expiry"], rows["rms_error"]):
    print(f"  {model} {expiry}: RMS error {rms * 100:.2f} vol points")
rejected = fit.rejected_records().to_dict()
print(f"rejected {rejected['strike'][0]:.0f} {rejected['kind'][0]}: {rejected['reason'][0]}")
print(f"arbitrage found: {len(fit.arbitrage_records())}")

# --- 3. Views --------------------------------------------------------------------
surface = fit.svi
between = now + dt.timedelta(days=2)
for name, expiry in (("1 day", day), ("2 days", between), ("32 days", month)):
    print(
        f"{name}: 95,000 strike {surface.vol(95_000.0, expiry):.3f}, ATM {surface.vol_at('ATM', expiry):.3f},"
        f" 25-delta risk reversal {surface.risk_reversal(0.25, expiry):.3f}, butterfly {surface.butterfly(0.25, expiry):.3f}"
    )

# --- 4. A spot move --------------------------------------------------------------
Dynamics = vols.SmileDynamics
for dynamics in (Dynamics.StickyStrike, Dynamics.StickyDelta):
    moved = surface.with_spot_shock(0.05, dynamics)
    print(f"spot up 5%, {dynamics}: 100,000 strike {moved.vol(100_000.0, week):.3f}, 25P {moved.vol_at('25P', week):.3f}")

# --- 5. An hour before expiry ----------------------------------------------------
call = products.ListedOption("BTC", quote="USDC", strike=100_500.0, expiry=day, kind=products.OptionKind.Call)
late = day - dt.timedelta(hours=1)
for dynamics in (Dynamics.StickyStrike, Dynamics.StickyDelta):
    g = surface.greeks(call, late, dynamics)
    print(f"{dynamics}: price {g.price:.1f}, delta {g.delta:.4f}, gamma {g.gamma * 1e3:.3f} per 1,000, vega {g.vega / 100:.2f}")
print(f"theta {g.theta / 24:.1f} an hour")
assert abs(call.model_price(surface.option_market(call, late), late) - g.price) < 1e-9
