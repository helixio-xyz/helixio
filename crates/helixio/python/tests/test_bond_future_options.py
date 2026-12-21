"""Options on listed bond futures from Python.

The quoted futures price and the contract's option vol
surface are market inputs keyed by a listed future (`CBOT-ZN-2027-03`); a
futures-style option is undiscounted and its American exercise adds nothing,
a paid one is discounted and an American one Barone-Adesi–Whaley; a template
drafts an option month with its venue's terms; the futures price has its own
risk axis and scenario selector. Risk against bumps is asserted in Rust (`tests/bond_future_options.rs`).
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on, risk_pair

D = datetime.date
VALUATION = D(2026, 10, 7)
CONTRACT = "CBOT-ZN-2027-03"
F = 111.25


def market(surface: hlx.vols.FutureOptionVolSurface | None = None) -> hlx.MarketContext:
    discount = hlx.curves.DiscountCurve(
        VALUATION,
        [(d, math.exp(-0.045 * (d - VALUATION).days / 365.0)) for d in (D(2027, 1, 4), D(2028, 1, 4))],
    )
    surface = surface or hlx.vols.FutureOptionVolSurface(
        VALUATION,
        [D(2026, 11, 20), D(2027, 2, 19)],
        [108.0, 112.0, 116.0],
        [[0.064, 0.060, 0.062], [0.066, 0.061, 0.063]],
    )
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", discount)
        .with_future_price(CONTRACT, F)
        .with_future_option_vols(CONTRACT, surface)
    )


def option(strike: float, kind: str, premium_style: str, exercise: str = "american") -> hlx.Instrument:
    return hlx.products.bond_future_option(
        CONTRACT, D(2027, 2, 19), strike=strike, currency="USD", kind=kind,
        premium_style=premium_style, exercise=exercise,
    )


def test_futures_style_parity_is_undiscounted_and_paid_parity_discounted() -> None:
    m = market()
    for k in (106.0, 111.25, 117.0):
        call = option(k, "call", "futures_style").npv(m) / 1000.0
        put = option(k, "put", "futures_style").npv(m) / 1000.0
        assert call - put == pytest.approx(F - k, abs=1e-12)
    paid_call = option(110.0, "call", "paid", "european").npv(m) / 1000.0
    paid_put = option(110.0, "put", "paid", "european").npv(m) / 1000.0
    diag = option(110.0, "call", "paid", "european").diagnostics(m)
    assert paid_call - paid_put == pytest.approx(diag.discount * (F - 110.0), abs=1e-12)


def test_a_paid_american_carries_an_early_exercise_premium() -> None:
    m = market()
    diag = option(122.0, "put", "paid").diagnostics(m)
    assert diag.early_exercise > 0.0
    assert diag.critical_price is not None and diag.critical_price < 122.0
    assert diag.vol_convention == hlx.vols.VolConvention.Lognormal
    assert diag.futures_price == F


def test_the_style_classes_cross_beside_their_strings() -> None:
    m = market()
    by_class = hlx.products.bond_future_option(
        CONTRACT, D(2027, 2, 19), strike=110.0, currency="USD",
        premium_style=hlx.products.PremiumStyle.FuturesStyle,
        exercise=hlx.products.ExerciseStyle.European,
    )
    assert by_class.npv(m) == option(110.0, "call", "futures_style", "european").npv(m)
    with pytest.raises(ValueError, match="premium style"):
        option(110.0, "call", "upfront")


def test_a_template_drafts_the_month() -> None:
    feb = hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 2, strike=112.5, kind="put")
    assert ("future_price", CONTRACT) in feb.market_data_needs()
    assert ("future_option_vol", CONTRACT) in feb.market_data_needs()
    assert feb.npv(market()) > 0.0
    # CBOT and Eurex roll a holiday rule Friday to the business day before;
    # ICE states no roll, so Good Friday 2027 is refused by date.
    assert hlx.products.bond_future_option_from_template("CBOT-OZN", 2027, 1, strike=112.5).npv(market()) > 0.0
    with pytest.raises(ValueError, match="2027-03-26"):
        hlx.products.bond_future_option_from_template("ICE-R-OPT", 2027, 4, strike=95.0)
    with pytest.raises(ValueError, match="USD-SOFR-OIS"):
        hlx.products.bond_future_option_from_template("USD-SOFR-OIS", 2027, 2, strike=112.5)


def test_a_template_drafts_a_weekly() -> None:
    weekly = hlx.products.weekly_bond_future_option_from_template(
        "CBOT-OZN", D(2027, 1, 8), strike=112.5, kind="put")
    assert ("future_price", CONTRACT) in weekly.market_data_needs()
    assert 0.0 < weekly.npv(market()) < hlx.products.bond_future_option_from_template(
        "CBOT-OZN", 2027, 2, strike=112.5, kind="put").npv(market())
    with pytest.raises(ValueError, match="quarterly or serial"):
        hlx.products.weekly_bond_future_option_from_template("CBOT-OZN", D(2026, 11, 20), strike=112.5)
    eurex = hlx.products.weekly_bond_future_option_from_template("EUREX-OGBL", D(2027, 1, 1), strike=130.0)
    assert ("future_price", "EUREX-FGBL-2027-03") in eurex.market_data_needs()


def test_a_bad_contract_or_a_missing_quote_is_refused() -> None:
    with pytest.raises(ValueError, match="month"):
        hlx.MarketContext(VALUATION).with_future_price("CBOT-ZN-2027-13", F)
    with pytest.raises(ValueError):
        hlx.MarketContext(VALUATION).with_future_price(CONTRACT, -1.0)
    unquoted = market().with_future_price("EUREX-FGBL-2026-12", 128.0)
    assert unquoted.future_price("EUREX-FGBL-2026-12") == 128.0
    assert market().try_future_price("EUREX-FGBL-2026-12") is None
    with pytest.raises(hlx.MissingMarketInputError, match="EUREX-FGBL-2026-12") as missing:
        market().future_price("EUREX-FGBL-2026-12")
    assert (missing.value.kind, missing.value.key) == ("future_price", "EUREX-FGBL-2026-12")
    assert unquoted.try_future_price("EUREX-FGBL-2026-12") == 128.0
    bund = hlx.products.bond_future_option(
        "EUREX-FGBL-2026-12", D(2026, 11, 20), strike=128.0, currency="USD",
        premium_style="futures_style",
    )
    # The market holds the discount curve the option declares, and no quote.
    with pytest.raises(hlx.PricingError, match="EUREX-FGBL-2026-12"):
        bund.npv(market())


def test_the_price_has_its_own_axis_and_selector() -> None:
    m = market()
    book = hlx.Book().add("P", option(116.0, "put", "paid"), 1.0)
    _, rows = risk_pair(book, m)
    deltas = {k: v for k, v in rows.to_rows() if k.startswith("future price")}
    assert list(deltas) == [f"future price {CONTRACT}"]
    up = on(book, m).under(hlx.Scenario("up").shift(f"future_price({CONTRACT})", 0.01)).npv()
    assert up - on(book, m).npv() == pytest.approx(deltas[f"future price {CONTRACT}"] * 0.01, rel=1e-3)
    vol_up = on(book, m).under(hlx.Scenario("vol").shift(f"future_option_vol({CONTRACT})", 0.10)).npv()
    assert vol_up > on(book, m).npv()


def test_contract_size_is_face_per_contract_as_on_the_future() -> None:
    """The option takes the face one contract delivers, 100,000 unless said,
    so a price point is worth a hundredth of it; `point_value` is retired."""
    base = hlx.products.bond_future_option(
        CONTRACT, D(2027, 2, 19), strike=116.0, currency="USD", premium_style="futures_style"
    )
    stated = hlx.products.bond_future_option(
        CONTRACT, D(2027, 2, 19), strike=116.0, currency="USD", premium_style="futures_style",
        contract_size=100_000.0,
    )
    doubled = hlx.products.bond_future_option(
        CONTRACT, D(2027, 2, 19), strike=116.0, currency="USD", premium_style="futures_style",
        contract_size=200_000.0,
    )
    m = market()
    assert stated.npv(m) == base.npv(m)
    assert doubled.npv(m) == pytest.approx(2.0 * base.npv(m), rel=1e-12)
    with pytest.raises(TypeError, match="point_value"):
        hlx.products.bond_future_option(
            CONTRACT, D(2027, 2, 19), strike=116.0, currency="USD", premium_style="futures_style",
            point_value=1_000.0,
        )
    with pytest.raises(ValueError, match="contract size must be positive"):
        hlx.products.bond_future_option(
            CONTRACT, D(2027, 2, 19), strike=116.0, currency="USD", premium_style="futures_style",
            contract_size=0.0,
        )
