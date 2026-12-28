"""Cash flows for synthetic USD index contracts."""

import datetime as dt

import pytest

from helixio import products, risk

EXPIRY = dt.datetime(2026, 12, 25, 8, tzinfo=dt.timezone.utc)
CUTOFF = EXPIRY - dt.timedelta(minutes=5)
TICK = dt.timedelta(microseconds=1)


def option(coin="BTC", kind="call", **changes):
    terms = dict(
        strike=100, kind=kind, trading_cutoff=CUTOFF, expiry=EXPIRY,
        index=f"Composite {coin}/USD", premium_currency="USDC",
        settlement_currency="USDC", cash_asset="USDC", multiplier=1.5,
    )
    return products.CryptoOption(coin, **(terms | changes))


@pytest.mark.parametrize("coin", ["BTC", "ETH"])
@pytest.mark.parametrize("side", [1, -1])
@pytest.mark.parametrize("kind,fixing,payment", [
    ("call", 90, 0), ("call", 100, 0), ("call", 120, 60),
    ("put", 90, 30), ("put", 100, 0), ("put", 120, 0),
])
def test_cash_and_replay(coin, side, kind, fixing, payment):
    contract = option(coin, kind)
    assert (contract.underlying, contract.index) == (coin, f"Composite {coin}/USD")
    assert (contract.trading_cutoff, contract.expiry) == (CUTOFF, EXPIRY)
    ledger = risk.CryptoOptionLedger(contract)
    ledger.fill("f", CUTOFF, quantity=2 * side, price=4, fee=1)
    assert ledger.value(5) == 15 * side
    assert ledger.cash("USDC") == -12 * side - 1
    for _ in range(2):
        ledger.fill("f", CUTOFF, quantity=2 * side, price=4, fee=1)
        ledger.settle("s", EXPIRY, quantity=-2 * side, final_index=fixing)
        rows = ledger.records().to_dict()
        assert rows["kind"] == ["premium", "fee", "settlement"]
        assert rows["amount"] == [-12 * side, -1, payment * side]
        assert rows["currency"] == ["USDC"] * 3
        assert ledger.cash("USDC") == (payment - 12) * side - 1
        assert ledger.quantity == ledger.value(10) == 0
    with pytest.raises(ValueError, match="conflicting"):
        ledger.settle("s", EXPIRY, quantity=-2 * side, final_index=fixing + 1)
    with pytest.raises(ValueError, match="already settled"):
        ledger.settle("late", EXPIRY, quantity=-2 * side, final_index=fixing)


@pytest.mark.parametrize("changes", [
    dict(coin="SOL"), dict(index="BTC/EUR"), dict(index="USD/BTC"),
    dict(index="ETH/USD"), dict(trading_cutoff=EXPIRY + TICK),
    dict(cash_asset="USD"), dict(cash_asset="BTC", settlement_currency="BTC"),
    dict(premium_currency=""), dict(strike=0), dict(multiplier=-1),
])
def test_invalid_terms(changes):
    with pytest.raises(ValueError):
        option(**changes)


def test_refusals_and_currency_balances():
    ledger = risk.CryptoOptionLedger(option(premium_currency="USD"))
    ledger.fill("a", CUTOFF, quantity=3, price=4, fee=1)
    ledger.fill("b", CUTOFF, quantity=-1, price=2, fee=1)
    with pytest.raises(ValueError, match="cutoff"):
        ledger.fill("c", CUTOFF + TICK, quantity=1, price=4, fee=1)
    with pytest.raises(ValueError, match="conflicting"):
        ledger.fill("a", CUTOFF, quantity=2, price=4, fee=1)
    with pytest.raises(ValueError, match="before expiry"):
        ledger.settle("s", EXPIRY - TICK, quantity=-2, final_index=120)
    with pytest.raises(ValueError, match="whole"):
        ledger.settle("s", EXPIRY, quantity=-1, final_index=120)
    for fixing in [None, float("nan"), -1]:
        with pytest.raises(ValueError, match="final index"):
            ledger.settle("s", EXPIRY, quantity=-2, final_index=fixing)
    assert ledger.quantity == 2
    assert (ledger.cash("USD"), ledger.cash("USDC")) == (-15, -2)
    ledger.settle("s", EXPIRY + TICK, quantity=-2, final_index=120)
    assert (ledger.cash("USD"), ledger.cash("USDC")) == (-15, 58)


def test_fractional_fills_close_without_dust():
    ledger = risk.CryptoOptionLedger(option("ETH", "put"))
    ledger.fill("a", CUTOFF, quantity=0.1, price=2, fee=0)
    ledger.fill("b", CUTOFF, quantity=0.2, price=2, fee=0)
    with pytest.raises(ValueError, match="whole"):
        ledger.settle("s", EXPIRY, quantity=-0.29999, final_index=90)
    ledger.settle("s", EXPIRY, quantity=-0.3, final_index=90)
    assert ledger.quantity == 0
    assert ledger.cash("USDC") == pytest.approx(3.6, abs=1e-14)


def test_fractional_fills_trade_back_to_flat():
    ledger = risk.CryptoOptionLedger(option("ETH", "put"))
    ledger.fill("a", CUTOFF, quantity=0.1, price=2, fee=0)
    ledger.fill("b", CUTOFF, quantity=0.2, price=2, fee=0)
    ledger.fill("c", CUTOFF, quantity=-0.3, price=2, fee=0)
    assert ledger.quantity == 0
    assert ledger.value(1000) == 0
    before = ledger.records().to_dict()
    with pytest.raises(ValueError, match="whole holding"):
        ledger.settle("s", EXPIRY, quantity=0, final_index=90)
    assert ledger.records().to_dict() == before
