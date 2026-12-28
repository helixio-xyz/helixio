"""Spellings on crypto options and their ledger."""

import datetime

import helixio as hlx

from round_trips import OPEN, _rt


def _crypto_option(**terms) -> hlx.products.CryptoOption:
    expiry = datetime.datetime(2026, 12, 25, 8, tzinfo=datetime.timezone.utc)
    given = dict(underlying="BTC", index="BTC/USD", premium_currency="USD",
                 settlement_currency="USDC") | terms
    return hlx.products.CryptoOption(
        **given, strike=100.0, expiry=expiry, trading_cutoff=expiry,
        cash_asset="USDC", kind="call")


ROWS = [
    ("CryptoOptionLedger.records", (OPEN, "caller event ids, cash labels, assets and timestamps", None)),
    ("CryptoOption.underlying", _rt("CryptoOption", lambda: (
        _crypto_option().underlying,
        _crypto_option(underlying=_crypto_option().underlying).underlying))),
    ("CryptoOption.index", _rt("CryptoOption", lambda: (
        _crypto_option().index,
        _crypto_option(index=_crypto_option().index).index))),
    ("CryptoOption.premium_currency", _rt("CryptoOption", lambda: (
        _crypto_option().premium_currency,
        _crypto_option(premium_currency=_crypto_option().premium_currency).premium_currency))),
    ("CryptoOption.settlement_currency", _rt("CryptoOption", lambda: (
        _crypto_option().settlement_currency,
        _crypto_option(settlement_currency=_crypto_option().settlement_currency).settlement_currency))),
]
