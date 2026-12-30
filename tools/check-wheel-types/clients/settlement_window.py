"""Typed reconstruction at expiry."""
from datetime import timedelta
from typing import assert_type

import helixio as h


def settlement(option: h.products.CryptoOption, spot: h.IntradayFixings) -> None:
    value = h.risk.SettlementWindow().value(
        option, option.expiry, spot, max_age=timedelta(minutes=1))
    assert_type(value, h.risk.WindowValue)
    assert_type(value.fair_value, float)
    assert_type(value.official, float | None)
