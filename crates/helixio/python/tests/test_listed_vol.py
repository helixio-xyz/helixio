"""The Python crossing of listed option surfaces, with Greeks checked against a
closed form written here; the core's own tests hold the rest
(`crates/helixrs/tests/listed_vol.rs`)."""

import datetime as dt
import math

import pytest

from helixio import products, risk, vols

NOW = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
HOUR = dt.timedelta(hours=1)
YEAR = dt.timedelta(days=365)
EXPIRY = NOW + 24 * HOUR
LATER = NOW + 168 * HOUR
SMILE = vols.SviParameters(1e-4, 0.01, -0.3, 0.002, 0.03)
WIDE = vols.SviParameters(2e-3, 0.03, -0.3, 0.005, 0.08)


def surface(**terms):
    slices = [
        vols.ListedVolSlice(LATER, NOW, 100_500.0, WIDE, discount=0.999),
        vols.ListedVolSlice(EXPIRY, NOW, 100_000.0, SMILE, discount=0.9999, quote_convention="premium"),
    ]
    return vols.ListedVolSurface("BTC", slices, quote="USDC", **terms)


def call(strike=100_500.0, expiry=EXPIRY, kind="call"):
    return products.ListedOption("BTC", quote="USDC", strike=strike, expiry=expiry, kind=kind)


def cdf(x):
    return 0.5 * math.erfc(-x / math.sqrt(2.0))


def premium(forward, strike, vol, years, discount, sign):
    s = vol * math.sqrt(years)
    d = math.log(forward / strike) / s + 0.5 * s
    return discount * sign * (forward * cdf(sign * d) - strike * cdf(sign * (d - s)))


def test_terms_cross_and_read_back():
    s = surface()
    assert (s.underlying, s.quote, s.time) == ("BTC", "USDC", NOW)
    assert s.delta_convention == vols.DeltaConvention.Fwd
    first = s.slices[0]
    assert (first.expiry, first.time, first.forward, first.discount) == (EXPIRY, NOW, 100_000.0, 0.9999)
    assert first.quote_convention == vols.OptionQuoteConvention.Premium
    assert [getattr(first.svi, name) for name in ("a", "b", "rho", "m", "sigma")] == [1e-4, 0.01, -0.3, 0.002, 0.03]
    assert first.svi.least_variance() == pytest.approx(1e-4 + 0.01 * 0.03 * math.sqrt(1 - 0.09))
    w = 1e-4 + 0.01 * (-0.3 * 0.018 + math.hypot(0.018, 0.03))
    assert first.svi.total_variance(0.02) == pytest.approx(w, rel=1e-14)
    assert s.vol(100_000.0 * math.exp(0.02), EXPIRY) == pytest.approx(math.sqrt(w / (24 * HOUR / YEAR)))
    assert s.forward(LATER) == 100_500.0
    assert s.discount(LATER) == pytest.approx(0.999)


def test_views_cross():
    s = surface()
    put, atm, up = (s.vol_at(quote, EXPIRY) for quote in ("25P", "ATM", "25C"))
    assert s.risk_reversal(0.25, EXPIRY) == pytest.approx(up - put, abs=1e-14)
    assert s.butterfly(0.25, EXPIRY) == pytest.approx((up + put) / 2 - atm, abs=1e-14)
    strike = s.strike_at("25C", EXPIRY)
    assert vols.fx_delta(100_000.0, strike, up, 24 * HOUR / YEAR, 1.0, "forward", "call") == pytest.approx(0.25)
    adjusted = surface(delta_convention="forward_premium")
    assert adjusted.strike_at("25C", EXPIRY) < strike
    table = s.term_structure().to_dict()
    assert table["forward"] == [100_000.0, 100_500.0]
    assert table["atm_vol"][0] == pytest.approx(s.vol(100_000.0, EXPIRY))
    assert len(s.arbitrage_records()) == 0


@pytest.mark.parametrize("left", [6 * HOUR, HOUR, HOUR / 4, HOUR / 60])
@pytest.mark.parametrize("dynamics", list(vols.SmileDynamics.members()))
@pytest.mark.parametrize("kind", ["call", "put"])
def test_greeks_near_expiry_match_a_closed_form_bumped(left, dynamics, kind):
    s, at, years = surface(), EXPIRY - left, left / YEAR
    sign = 1 if kind == "call" else -1
    strike = 100_000.0 * math.exp(sign * 0.25 * math.sqrt(years))
    rate = -math.log(0.9999) / (24 * HOUR / YEAR)

    def smile(forward):
        x = math.log(strike / forward) - 0.002
        return math.sqrt((1e-4 + 0.01 * (-0.3 * x + math.hypot(x, 0.03))) / (24 * HOUR / YEAR))

    f, v = 100_000.0, smile(100_000.0)
    follows = dynamics == vols.SmileDynamics.StickyDelta

    def value(forward=f, vol=None, t=years):
        vol = vol if vol is not None else smile(forward) if follows else v
        return premium(forward, strike, vol, t, math.exp(-rate * t), sign)

    greeks = s.greeks(call(strike, kind=kind), at, dynamics)
    assert (greeks.forward, greeks.vol) == pytest.approx((f, v))
    assert greeks.discount == pytest.approx(math.exp(-rate * years))
    assert greeks.price == pytest.approx(value(), rel=1e-9)
    h = 0.01 * f * v * math.sqrt(years)
    assert greeks.delta == pytest.approx((value(f + h) - value(f - h)) / (2 * h), rel=1e-4)
    assert greeks.gamma == pytest.approx((value(f + h) - 2 * value() + value(f - h)) / h**2, rel=1e-3)
    assert greeks.vega == pytest.approx((value(vol=v + 1e-4) - value(vol=v - 1e-4)) / 2e-4, rel=1e-5)
    dt_ = 1e-3 * years
    assert greeks.theta == pytest.approx(-(value(t=years + dt_) - value(t=years - dt_)) / (2 * dt_) / 365, rel=1e-5)


def test_the_market_prices_the_option_and_feeds_the_pnl():
    s, option, at = surface(), call(), EXPIRY - HOUR
    market = s.option_market(option, at)
    assert isinstance(market, risk.OptionMarket)
    greeks = s.greeks(option, at, "sticky_strike")
    assert isinstance(greeks, risk.ListedOptionGreeks)
    assert option.model_price(market, at) == pytest.approx(greeks.price)
    assert option.model_price(greeks.market, at) == pytest.approx(greeks.price)
    for wrong in (NOW - HOUR, EXPIRY + HOUR):
        with pytest.raises(ValueError, match="expiry|observed"):
            s.option_market(option, wrong)
    other = products.ListedOption("ETH", quote="USDC", strike=1.0, expiry=EXPIRY, kind="call")
    with pytest.raises(ValueError, match="BTC/USDC"):
        s.option_market(other, at)


def test_a_spot_shock_holds_strikes_or_deltas():
    s = surface()
    held, floating = (s.with_spot_shock(0.05, dynamics) for dynamics in ("sticky_strike", "sticky_delta"))
    assert held.forward(EXPIRY) == floating.forward(EXPIRY) == pytest.approx(105_000.0)
    before = s.vol(100_000.0, EXPIRY)
    assert held.vol(100_000.0, EXPIRY) == pytest.approx(before)
    assert floating.vol(105_000.0, EXPIRY) == pytest.approx(before)
    assert floating.vol(100_000.0, EXPIRY) > held.vol(100_000.0, EXPIRY) + 0.01
    assert floating.vol_at("25P", EXPIRY) == pytest.approx(s.vol_at("25P", EXPIRY))


def chain(convention="vol", smile=SMILE, expiry=EXPIRY):
    years = (expiry - NOW) / YEAR
    rows = []
    for i in range(-8, 9):
        k = 0.012 * i
        strike, vol = 100_000.0 * math.exp(k), math.sqrt(smile.total_variance(k) / years)
        sign = 1 if i >= 0 else -1
        value = vol if convention == "vol" else premium(100_000.0, strike, vol, years, 0.9999, sign)
        rows.append((strike, "call" if i >= 0 else "put", value))
    return rows


def test_a_premium_chain_reprices_with_its_rejects_listed():
    quotes = chain("premium")
    bad = [(-1.0, "call", 1.0), (90_000.0, "call", 5.0)]
    chains = [vols.OptionChain(EXPIRY, NOW, 100_000.0, quotes + bad, discount=0.9999, quote_convention="premium")]
    fit = vols.calibrate_listed_vols("BTC", chains, quote="USDC")
    for strike, kind, value in quotes:
        option = call(strike, kind=kind)
        assert option.model_price(fit.svi.option_market(option, NOW), NOW) == pytest.approx(value, abs=1e-2)
    residuals = fit.residual_records().to_dict()
    assert len(residuals["strike"]) == 17
    assert max(map(abs, residuals["svi_error"])) < 1e-5
    rejected = fit.rejected_records().to_dict()
    assert rejected["reason"] == ["strike is not positive and finite", "no implied volatility"]
    rows = fit.parameters().to_dict()
    assert rows["model"] == ["svi", "ssvi"]
    assert rows["quote_convention"] == ["premium"] * 2
    assert rows["accepted"][0] == "true"
    rho, eta, gamma = fit.ssvi_parameters
    assert eta * (1 + abs(rho)) < 2 and 0 < gamma < 0.5
    assert fit.ssvi.slices[0].expiry == EXPIRY


def test_arbitrage_is_reported_and_a_short_chain_refused():
    high = vols.SviParameters(5e-3, 0.03, -0.3, 0.005, 0.08)
    chains = [
        vols.OptionChain(EXPIRY, NOW, 100_000.0, chain(smile=high)),
        vols.OptionChain(LATER, NOW, 100_000.0, chain(smile=WIDE, expiry=LATER)),
    ]
    found = vols.calibrate_listed_vols("BTC", chains, quote="USDC").arbitrage_records().to_dict()
    assert (found["source"], found["kind"]) == (["svi"], ["calendar"])
    assert found["earlier_expiry"][0].startswith("2026-12-29T08:00")
    short = vols.OptionChain(EXPIRY, NOW, 100_000.0, chain()[:4])
    with pytest.raises(ValueError, match="4 usable strikes"):
        vols.calibrate_listed_vols("BTC", [short], quote="USDC")
    with pytest.raises(ValueError, match="forward"):
        surface(delta_convention="spot")
    with pytest.raises(ValueError, match="rho"):
        vols.SviParameters(0.1, 0.1, 1.0, 0.0, 0.1)
