"""Independent normal quadrature and finite differences on synthetic ETH."""
import datetime as dt
import math

import pytest

import helixio as h

END = dt.datetime(2026, 12, 25, 8, tzinfo=dt.timezone.utc)
AGE = dt.timedelta(minutes=15)
MID = END - AGE
START = MID - AGE
WINDOW = h.risk.SettlementWindow()


def option(kind):
    return h.products.CryptoOption(
        "ETH", strike=100, kind=kind, trading_cutoff=START, expiry=END,
        index="ETH/USD", premium_currency="USDC", settlement_currency="USDC", cash_asset="USDC",
    )


def row(time, value, delay=dt.timedelta(), revision=1):
    return h.IntradayFixing("ETH/USD", source="test", effective_at=time,
                            published_at=time + delay, revision=revision, value=value)


def integral(forward, strike, deviation, sign):
    # Simpson integration from the exercise boundary to ten standard deviations.
    boundary = math.log(strike / forward) / deviation + deviation / 2
    step = (10 * sign - boundary) / 4096

    def term(i):
        z = boundary + i * step
        level = forward * math.exp(deviation * z - deviation**2 / 2)
        return sign * (level - strike) * math.exp(-z*z / 2) / math.sqrt(2 * math.pi)

    return abs(step) / 3 * (term(0) + term(4096) + math.fsum(
        (4 if i % 2 else 2) * term(i) for i in range(1, 4096)))


@pytest.mark.parametrize("kind,sign", [("call", 1), ("put", -1)])
def test_conditional_value_and_greeks(kind, sign):
    contract = option(kind)
    spot = h.IntradayFixings([row(START, 98), row(MID, 102)])

    def price(f=102, vol=1, at=MID):
        smile = h.vols.SviParameters(vol**2 / 17520, 0, 0, 0, 1)
        surface = h.vols.ListedVolSurface(
            "ETH", [h.vols.ListedVolSlice(END, START, f, smile)], quote="USDC")
        return WINDOW.value(contract, at, spot, max_age=AGE, surface=surface)

    v = price()
    assert price(at=START).venue_reference == 102
    assert (v.running_average, v.venue_reference) == (98, 100)
    assert v.venue_mark == pytest.approx(integral(100, 100, math.sqrt(1/35040), sign), abs=1e-10)
    assert v.fair_value == pytest.approx(integral(51, 51, math.sqrt(1/105120), sign), abs=1e-10)
    for bump in (0.001, 0.0005):
        up, down = price(102+bump).fair_value, price(102-bump).fair_value
        assert v.delta == pytest.approx((up-down)/(2*bump), abs=1e-7)
        assert v.gamma == pytest.approx((up+down-2*v.fair_value)/bump**2, abs=1e-6)
        dv = price(vol=1+bump).fair_value - price(vol=1-bump).fair_value
        assert v.vega == pytest.approx(dv/(2*bump), abs=1e-8)
    # Forward roll adds observations at 102 on the right of MID.
    later = price(at=MID + dt.timedelta(seconds=0.01))
    assert v.theta == pytest.approx((later.fair_value-v.fair_value)*8640000, rel=1e-5)
    last = price(at=END-dt.timedelta(microseconds=1))
    assert last.remaining_weight == pytest.approx(1e-6/1800)
    settled = WINDOW.value(contract, END, spot, max_age=AGE)
    assert settled.venue_mark == settled.fair_value == settled.delta == 0
    assert settled.official is None


def test_delayed_official_and_revisions():
    contract = option("call")
    spot = h.IntradayFixings([row(START, 98), row(MID, 104), row(MID, 106, AGE*2, 2)])
    published = h.IntradayFixings([row(END, 105, AGE)])
    with pytest.raises(ValueError, match="official.*missing"):
        WINDOW.value(contract, END, spot, max_age=AGE, official=published)
    assert WINDOW.value(contract, END, spot, max_age=AGE).running_average == 101
    v = WINDOW.value(contract, END+AGE, spot, max_age=AGE, official=published)
    assert (v.running_average, v.official, v.difference) == (102, 105, 3)
    ledger = h.risk.CryptoOptionLedger(contract)
    ledger.fill("buy", START, quantity=1, price=1, fee=0)
    ledger.settle("payment", END+AGE, quantity=-1, final_index=v.official)
    assert ledger.cash("USDC") == 4


def test_window_profile_and_first_sample():
    contract = option("put")
    spot = h.IntradayFixings([row(MID, 99)])
    with pytest.raises(ValueError, match="spot at .*missing"):
        WINDOW.value(contract, END, spot, max_age=AGE)
    with pytest.raises(ValueError, match="UTC expiry"):
        h.risk.SettlementWindow(expiry_hour=9).value(contract, END, spot, max_age=AGE)
    short = h.risk.SettlementWindow(minutes=15)
    assert short.value(contract, END, spot, max_age=AGE).fair_value == 1
    with pytest.raises(ValueError, match="spot at .*stale"):
        short.value(contract, END, spot, max_age=AGE/2)
