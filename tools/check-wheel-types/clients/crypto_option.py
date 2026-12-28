"""Typed calls that book and settle a crypto option."""

from datetime import datetime
from typing import assert_type

import helixio as hlx


def crypto_booking(cutoff: datetime, expiry: datetime) -> None:
    option = hlx.products.CryptoOption(
        "BTC", strike=100., kind="put", trading_cutoff=cutoff, expiry=expiry,
        index="BTC/USD", premium_currency="USD", settlement_currency="USD", cash_asset="USD",
    )
    ledger = hlx.risk.CryptoOptionLedger(option)
    ledger.fill("buy", cutoff, quantity=1., price=4., fee=1.)
    ledger.settle("expiry", expiry, quantity=-1., final_index=90.)
    assert_type(ledger.cash("USD"), float)
