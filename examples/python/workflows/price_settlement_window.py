"""Price and settle an ETH option during a spot averaging window.

What it is
    A synthetic cash call with a 30-minute TWAP ending at 08:00 UTC.

Convention
    USD points per ETH paid in USDC. Spot is held until the next sample.

What it shows
    1. A flat volatility smile and synthetic spot history.
    2. A halfway mark and a conditional average option value.
    3. A payment using the published index.

Limitations
    First-order lognormal approximation with a flat forward.

Market
    Synthetic data.

Run (from examples/python)
    python -m workflows.price_settlement_window
    cargo run -p helixio-examples --example workflows-price_settlement_window
"""
import datetime as dt

import helixio as hlx

# --- 1. Contract and observations ---
expiry = dt.datetime(2026, 12, 25, 8, tzinfo=dt.timezone.utc)
age = dt.timedelta(minutes=15)
start = expiry - 2 * age
option = hlx.products.CryptoOption(
    "ETH", strike=2000, kind=hlx.products.OptionKind.Call, trading_cutoff=start, expiry=expiry,
    index="ETH/USD", premium_currency="USDC", settlement_currency="USDC", cash_asset="USDC",
)
smile = hlx.vols.SviParameters(1 / 17520, 0, 0, 0, 1)
slice_ = hlx.vols.ListedVolSlice(expiry, start, 2002, smile)
surface = hlx.vols.ListedVolSurface("ETH", [slice_], quote="USDC")


def fixing(time, value):
    return hlx.IntradayFixing("ETH/USD", source="synthetic", effective_at=time,
                              published_at=time, revision=1, value=value)


spot = hlx.IntradayFixings([fixing(start, 1998), fixing(start + age, 2010)])
official = hlx.IntradayFixings([fixing(expiry, 2005)])

# --- 2. Halfway ---
window = hlx.risk.SettlementWindow()
mid = window.value(option, start + age, spot, max_age=age, surface=surface)
print(f"Reference {mid.venue_reference:.2f}  Mark {mid.venue_mark:.2f}  Fair {mid.fair_value:.2f}")

# --- 3. Payment ---
end = window.value(option, expiry, spot, max_age=age, official=official)
ledger = hlx.risk.CryptoOptionLedger(option)
ledger.fill("buy", start, quantity=1, price=3, fee=0)
ledger.settle("expiry", expiry, quantity=-1, final_index=end.official)
print(f"TWAP {end.running_average:.2f}  Official {end.official:.2f}  P&L {ledger.cash('USDC'):.2f}")
