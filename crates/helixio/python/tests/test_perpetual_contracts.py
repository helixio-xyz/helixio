"""Inverse and quanto perpetuals in intraday P&L and in option packages.

Expected figures are worked by hand in the comments. The data is synthetic.
"""

import datetime as dt

import pytest

from helixio import products, risk

START = dt.datetime(2026, 12, 23, 0, tzinfo=dt.timezone.utc)
END = START + dt.timedelta(hours=8)


def at(hour: float) -> dt.datetime:
    return START + dt.timedelta(hours=hour)


def inverse() -> products.InversePerpetual:
    # 100 USD of notional per contract, paid in BTC.
    return products.InversePerpetual("BTC", quote="USD", multiplier=100.0)


def quanto() -> products.QuantoPerpetual:
    # One ETH per contract, quoted in USD, paid in BTC at 0.05 BTC per USD.
    return products.QuantoPerpetual("ETH", quote="USD", settlement="BTC", conversion_rate=0.05)


def explain(contract, closing: float, fills, closing_price: float) -> float:
    position = risk.PositionActivity(
        "POS",
        contract,
        opening_quantity=0.0,
        closing_quantity=closing,
        closing_mark=risk.MarkPrice(END, closing_price),
        fills=fills,
    )
    report = risk.explain_intraday_pnl([position], START, END, max_mark_age=dt.timedelta(minutes=1))
    assert report.residual() == pytest.approx(0.0, abs=1e-12)
    return report.total()


def test_an_inverse_short_through_a_partial_exit_is_one_six_hundredth_of_a_btc():
    # Sell 10 at 50 000 and buy back 4 at 48 000, marked 45 000 at the close:
    # 1 000 × (1/45 000 − 1/50 000) − 400 × (1/45 000 − 1/48 000) = 1/450 − 1/1800 = 1/600.
    fills = [risk.PositionFill(at(1), -10.0, 50_000.0), risk.PositionFill(at(4), 4.0, 48_000.0)]
    assert explain(inverse(), -6.0, fills, 45_000.0) == pytest.approx(1 / 600, abs=1e-12)


def test_an_inverse_conversion_shock_moves_the_open_position_with_the_contract_price():
    # The same short still holds 6 contracts. Marked at 40 000 its P&L is
    # 1 000 × (1/40 000 − 1/50 000) − 400 × (1/40 000 − 1/48 000) = 1/300 BTC,
    # worth 133.33 USD. At 45 000 it is 1/600 BTC, worth 75 USD.
    fills = [risk.PositionFill(at(1), -10.0, 50_000.0), risk.PositionFill(at(4), 4.0, 48_000.0)]
    btc_at_45 = explain(inverse(), -6.0, fills, 45_000.0)
    btc_at_40 = explain(inverse(), -6.0, fills, 40_000.0)
    assert btc_at_45 == pytest.approx(1 / 600, abs=1e-12)
    assert btc_at_40 == pytest.approx(1 / 300, abs=1e-12)
    assert btc_at_45 * 45_000 == pytest.approx(75.0, abs=1e-9)
    assert btc_at_40 * 40_000 == pytest.approx(400 / 3, abs=1e-9)


def test_an_inverse_long_through_a_partial_exit():
    # Buy 10 at 50 000, sell 4 at 52 000, marked 55 000 at the close.
    fills = [risk.PositionFill(at(1), 10.0, 50_000.0), risk.PositionFill(at(4), -4.0, 52_000.0)]
    expected = 1_000 * (1 / 50_000 - 1 / 55_000) - 400 * (1 / 52_000 - 1 / 55_000)
    assert explain(inverse(), 6.0, fills, 55_000.0) == pytest.approx(expected, abs=1e-12)


def test_a_quanto_long_through_a_partial_exit_is_paid_at_the_fixed_rate():
    # Buy 4 ETH at 3 000, sell 1 at 3 200, marked 3 300: 4 × 300 × 0.05 − 1 × 100 × 0.05 = 55 BTC.
    fills = [risk.PositionFill(at(1), 4.0, 3_000.0), risk.PositionFill(at(4), -1.0, 3_200.0)]
    assert explain(quanto(), 3.0, fills, 3_300.0) == pytest.approx(55.0, abs=1e-9)


def test_a_quanto_short_loses_its_price_move_at_the_fixed_rate():
    # Sell 4 ETH at 3 000 and mark 3 300: −4 × 300 × 0.05 = −60 BTC.
    fills = [risk.PositionFill(at(1), -4.0, 3_000.0)]
    assert explain(quanto(), -4.0, fills, 3_300.0) == pytest.approx(-60.0, abs=1e-9)


def test_a_package_refuses_an_inverse_perpetual_leg():
    # A package values its legs as size times price, which an inverse perpetual does not follow.
    option = products.ListedOption(
        "BTC",
        quote="USDC",
        strike=100.0,
        expiry=dt.datetime(2026, 12, 25, 8, tzinfo=dt.timezone.utc),
        kind="call",
    )
    legs = [products.PackageLeg(inverse(), 1.0), products.PackageLeg(option, -1.0)]
    with pytest.raises(ValueError, match="linear perpetuals"):
        products.OptionPackage(legs)


def test_a_package_refuses_a_quanto_perpetual_leg():
    option = products.ListedOption(
        "ETH",
        quote="USD",
        strike=3_000.0,
        expiry=dt.datetime(2026, 12, 25, 8, tzinfo=dt.timezone.utc),
        kind="call",
    )
    legs = [products.PackageLeg(quanto(), 1.0), products.PackageLeg(option, -1.0)]
    with pytest.raises(ValueError, match="quanto"):
        products.OptionPackage(legs)
