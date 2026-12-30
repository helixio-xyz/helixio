"""The window reports the reusable contract index."""
import datetime as dt

import helixio as h
from round_trips import _rt
from round_trips.crypto_option import _crypto_option


def index_pair():
    contract = _crypto_option()
    spot = h.IntradayFixings([h.IntradayFixing(
        contract.index, source="test", effective_at=contract.trading_cutoff - dt.timedelta(hours=1),
        published_at=contract.trading_cutoff, revision=1, value=100)])
    value = h.risk.SettlementWindow().value(
        contract, contract.expiry, spot, max_age=dt.timedelta(hours=1))
    return value.index, _crypto_option(index=value.index).index


ROWS = [("WindowValue.index", _rt("CryptoOption", index_pair))]
