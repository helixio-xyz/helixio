"""Booking a European crypto option in three steps.

What it is
    A synthetic BTC call on a USD index, settled in cash.

Convention
    A buy pays premium and a sale receives it. Either side pays the fee.
    Each USD point pays one USDC per BTC. Times are UTC.

What it shows
    1. separate cutoff and expiry instants;
    2. two quarter-BTC contracts costing 200 plus a fee of 3;
    3. one settlement of 500 even when delivered twice.

Limitations
    The caller supplies the final index. No FX conversion or averaging.

Market
    Made-up data for illustration.

Run (from examples/python)
    python -m workflows.book_crypto_option
    cargo run -p helixio-examples --example workflows-book_crypto_option
"""

import datetime as dt

from helixio import products, risk

# --- 1. Contract ---
expiry = dt.datetime(2026, 12, 25, 8, tzinfo=dt.timezone.utc)
cutoff = expiry - dt.timedelta(minutes=5)
contract = products.CryptoOption(
    "BTC", strike=60_000, kind=products.OptionKind.Call, multiplier=0.25,
    trading_cutoff=cutoff, expiry=expiry, index="Composite BTC/USD",
    premium_currency="USDC", settlement_currency="USDC", cash_asset="USDC",
)
ledger = risk.CryptoOptionLedger(contract)

# --- 2. Premium and fee ---
ledger.fill("buy", cutoff, quantity=2, price=400, fee=3)
print(f"Booking cash {ledger.cash('USDC'):.2f} USDC")

# --- 3. Expiry and replay ---
for _ in range(2):
    ledger.settle("expiry", expiry, quantity=-2, final_index=61_000)
print(f"Cash entries {len(ledger.records())}  P&L {ledger.cash('USDC'):.2f} USDC  Open {ledger.quantity:.2f}")
