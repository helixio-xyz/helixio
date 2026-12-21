"""Independent delivery, lattice, simulation and cohort checks."""

from datetime import date
from math import exp, log
from statistics import NormalDist
import pytest
import helixio as h

START = date(2026, 5, 21)
END = date(2027, 5, 21)


def test_burnout_reweights_surviving_borrowers():
    pool = h.products.mortgage_pool(
        "USD",
        START,
        original_months=120,
        remaining_months=120,
        original_balance=100.0,
        wac=0.06,
        pass_through=0.055,
        cpr=0.02,
    )
    curve = h.curves.DiscountCurve.flat(START, 0.03)
    terms = dict(slow_share=0.4, slow_response=0.0, response=5.0, margin=0.01)
    out = h.bonds.mortgage_burnout(pool, curve, spread=0.005, **terms)
    for month, share in enumerate(out["slow_share"]):
        slow = 0.4 * 0.98 ** (month / 12)
        fast = 0.6 * 0.88 ** (month / 12)
        assert share == pytest.approx(slow / (slow + fast), abs=2e-12)
    for vol in [0.0, 0.012]:
        out = h.bonds.mortgage_burnout(
            pool, curve, spread=0.005, volatility=vol, **terms
        )
        expected = sum(
            w
            * h.bonds.mortgage_price_at_oas(
                pool, curve, 0.005, volatility=vol, margin=0.01, response=r
            )
            for w, r in [(0.4, 0.0), (0.6, 5.0)]
        )
        assert sum(out["payment_pv"]) == pytest.approx(expected, abs=1e-10)
        solved = h.bonds.mortgage_burnout(
            pool, curve, price=expected, volatility=vol, **terms
        )
        assert solved["oas"][0] == pytest.approx(0.005, abs=1e-11)
    for options in [
        {},
        dict(price=100, spread=0),
        dict(spread=0, slow_share=1.1),
        dict(spread=0, slow_response=6.0),
    ]:
        with pytest.raises(ValueError):
            h.bonds.mortgage_burnout(pool, curve, **(terms | options))


def test_credit_term_structure_and_exercise():
    curve = h.curves.DiscountCurve.flat(START, 0.03)
    bond = h.products.fixed_rate_bond(
        "USD", START, END, coupon=0.0, frequency="6M", day_count="30/360", face=100.0
    )

    def trade(**kw):
        return h.products.lattice_convertible(
            bond,
            equity="SYN",
            conversion_ratio=2.0,
            conversion_start=START,
            steps=128,
            credit_spread=0.012,
            **kw,
        )

    def report(note, spot=47.0, **kw):
        return h.bonds.convertible_risk(note, curve, spot, 0.22, **kw)

    note = trade()
    cash = report(
        note, 0.01, spreads=[(0.5, 0.01), (1.0, 0.02)], grids=[16, 32, 64, 128]
    )
    for n, price in zip(cash["steps"], cash["price"]):
        assert price == pytest.approx(
            100 * ((1 + 0.04 / n) * (1 + 0.05 / n)) ** (-n / 2), abs=1e-10
        )
    assert abs(cash["price"][-1] - 100 * exp(-0.045)) < abs(
        cash["price"][0] - 100 * exp(-0.045)
    )
    vol = h.vols.FutureOptionVolSurface(START, [END], [50.0], [[0.22]], "lognormal")

    def npv(x):
        market = (
            h.MarketContext(START)
            .with_discount("USD", curve)
            .with_equity_spot("SYN", x)
            .with_equity_vols("SYN", vol)
        )
        return note.npv(market)

    lo, base, hi = map(npv, [46.53, 47.0, 47.47])
    result = report(note)
    assert result["price"][0] == pytest.approx(base)
    assert result["delta"][0] == pytest.approx((hi - lo) / 0.94)
    assert result["gamma"][0] == pytest.approx(
        (hi + lo - 2 * base) / 0.47**2, abs=1e-10
    )
    assert result["vega"][0] > 0 and result["cs01"][0] < 0
    assert report(note, spreads=[(1.0, 0.0121)])["price"][0] - base == pytest.approx(
        result["cs01"][0]
    )
    callable_note = trade(calls=[("2026-11-21", 95.0)])
    assert (
        report(callable_note)["price"][0]
        < report(callable_note, trigger=10000.0)["price"][0]
        == pytest.approx(base)
    )
    dividend = trade(dividend_yield=0.04)
    assert report(dividend, protection=1.0)["price"][0] > report(dividend)["price"][0]
    for kw in [
        dict(grids=[1]),
        dict(protection=1.5),
        dict(trigger=-1),
        dict(spreads=[(1.0, 0.1), (1.0, 0.0)]),
    ]:
        with pytest.raises(h.HelixError):
            report(note, **kw)


def fx(kind, **kw):
    terms = dict(
        spot=1.1,
        strike=1.08,
        times=[0.25, 0.5, 1.0],
        domestic=0.04,
        foreign=0.02,
        volatility=0.15,
        paths=8192,
    )
    return h.models.fx_path_risk(kind, **(terms | kw))


def test_fx_paths_and_error_estimates():
    for kind, level in [
        ("arithmetic", 1.2),
        ("geometric", (1.5 * 1.1**3) ** 0.25),
        ("lookback", 1.5),
    ]:
        result = fx(kind, history=[1.5], volatility=0.0, foreign=0.04)
        assert result["estimate"][0] == pytest.approx(exp(-0.04) * (level - 1.08))
        assert result["stderr"][0] == 0
    call = fx("vanilla", paths=65536)
    cdf = NormalDist().cdf

    def exact(s, v):
        f = s * exp(0.02)
        d = log(f / 1.08) / v + v / 2
        return exp(-0.04) * (f * cdf(d) - 1.08 * cdf(d - v))

    lo, base, hi = [exact(s, 0.15) for s in [1.089, 1.1, 1.111]]
    for val, se, ref in zip(
        call["estimate"],
        call["stderr"],
        [
            base,
            (hi - lo) / 0.022,
            (lo + hi - 2 * base) / 0.011**2,
            exact(1.1, 0.16) - base,
        ],
    ):
        assert abs(val - ref) < 5 * se + 1e-10
    digital = fx("digital")
    ref = exp(-0.04) * cdf(log(1.1 * exp(0.02) / 1.08) / 0.15 - 0.075)
    assert abs(digital["estimate"][0] - ref) < 5 * digital["stderr"][0]
    assert fx("arithmetic")["estimate"][0] >= fx("geometric")["estimate"][0]
    assert (
        fx("lookback", put=True)["estimate"][0]
        >= fx("vanilla", put=True)["estimate"][0]
    )


@pytest.mark.parametrize(
    "kind,opts,plain",
    [
        ("barrier", {}, "vanilla"),
        ("quanto_barrier", dict(quanto=(0.8, 0.17, 0.03), correlation=-0.4), "quanto"),
        (
            "two_asset_barrier",
            dict(second=(1.1, 0.01, 0.22), correlation=0.4),
            "vanilla",
        ),
    ],
)
def test_fx_in_out_parity(kind, opts, plain):
    total = fx(plain, **(opts if plain == "quanto" else {}))["estimate"]
    a, b = [
        fx(kind, barrier=(1.23, True, inside), **opts)["estimate"]
        for inside in (True, False)
    ]
    assert a[0] > 0 and b[0] > 0
    assert [x + y for x, y in zip(a, b)] == pytest.approx(total, abs=1e-10)
    with pytest.raises(ValueError):
        fx(kind, **opts)


@pytest.mark.parametrize(
    "kind,opts",
    [
        ("geometric", {"history": [1.06, 1.12]}),
        ("barrier", {"barrier": (1.105, True, False)}),
        ("lookback", {"history": [1.09], "put": True}),
        ("quanto", {"quanto": (0.8, 0.17, 0.03), "correlation": -0.4}),
    ],
)
def test_path_bumps_match_separate_repricing(kind, opts):
    def price(spot, volatility):
        return fx(kind, **opts, spot=spot, volatility=volatility, paths=512)[
            "estimate"
        ][0]

    for bump in (0.01, 0.005):
        h = 1.1 * bump
        estimates = fx(kind, **opts, paths=512, bump=bump)["estimate"]
        lo, mid, hi = [price(x, 0.15) for x in (1.1 - h, 1.1, 1.1 + h)]
        assert list(estimates) == pytest.approx(
            [
                mid,
                (hi - lo) / (2 * h),
                (hi - 2 * mid + lo) / h**2,
                price(1.1, 0.16) - mid,
            ],
            abs=1e-10,
        )


def test_convertible_terms_survive_booking_and_scenario_overrides():
    import pickle

    end = date(2030, 5, 21)
    curve = h.curves.DiscountCurve.flat(START, 0.036)
    bond = h.products.fixed_rate_bond(
        "USD",
        START,
        end,
        coupon=0.028,
        frequency="Annual",
        day_count="ACT/365.FIXED",
        face=100.0,
    )
    terms = dict(spreads=[(1.3, 0.009), (3.2, 0.023)], trigger=59.0, protection=0.65)

    def trade(**kw):
        return h.products.lattice_convertible(
            bond,
            equity="SYN",
            conversion_ratio=2.0,
            conversion_start=END,
            dividend_yield=0.028,
            steps=160,
            calls=[("2027-09-12", 104.0), ("2029-10-13", 101.0)],
            puts=[("2028-07-11", 97.0)],
            **kw,
        )

    def market(spot=49.0, sigma=0.26):
        vol = h.vols.FutureOptionVolSurface(
            START, [end], [50.0], [[sigma]], "lognormal"
        )
        return (
            h.MarketContext(START)
            .with_discount("USD", curve)
            .with_equity_spot("SYN", spot)
            .with_equity_vols("SYN", vol)
        )

    note = trade(**terms)
    book = h.Book().add("C", note).attach_market(market())
    base = note.npv(market())
    assert pickle.loads(pickle.dumps(book)).npv() == pytest.approx(base)

    def risk(**kw):
        return h.bonds.convertible_risk(note, curve, 49.0, 0.26, **kw)

    for overrides in [dict(spreads=[]), dict(trigger=0.0), dict(protection=0.0)]:
        expected = trade(**(terms | overrides)).npv(market())
        assert risk(**overrides)["price"][0] == pytest.approx(expected)
        assert abs(expected - base) > 1e-6
    result = risk()
    assert result["steps"][0] == 160
    assert result["price"][0] == pytest.approx(base)
    shifted = [(t, s + 0.0001) for t, s in terms["spreads"]]
    assert result["cs01"][0] == pytest.approx(
        trade(**(terms | dict(spreads=shifted))).npv(market()) - base
    )
    assert result["vega"][0] == pytest.approx(note.npv(market(sigma=0.27)) - base)
    assert result["delta"][0] == pytest.approx(
        (note.npv(market(49.49)) - note.npv(market(48.51))) / 0.98
    )
    for invalid in [
        dict(credit_spread=0.01),
        dict(spreads=[(2.0, 0.01), (1.0, 0.02)]),
        dict(trigger=float("nan")),
        dict(protection=1.01),
    ]:
        with pytest.raises((h.HelixError, ValueError)):
            trade(**(terms | invalid))
