"""The Python crossing of price distributions and raw option quotes; the core's
own tests hold the numbers (`crates/helixrs/tests/price_distribution.rs`)."""

import datetime as dt
import math

import pytest

from helixio import vols

NOW = dt.datetime(2026, 12, 28, 8, tzinfo=dt.timezone.utc)
DAY = dt.timedelta(days=1)
EXPIRY = NOW + 73 * DAY
YEARS = 0.2
FORWARD, DISCOUNT = 100.0, 0.99


def cdf(x):
    return 0.5 * math.erfc(-x / math.sqrt(2.0))


def premium(strike, kind, vol=0.3):
    s, sign = vol * math.sqrt(YEARS), 1 if kind == "call" else -1
    d = math.log(FORWARD / strike) / s + 0.5 * s
    return DISCOUNT * sign * (FORWARD * cdf(sign * d) - strike * cdf(sign * (d - s)))


def columns():
    rows = [(float(k), kind) for k in range(70, 145, 5) for kind in ("call", "put")]
    mids = [premium(*row) for row in rows]
    return {
        "strikes": [k for k, _ in rows],
        "kinds": [kind for _, kind in rows],
        "bids": [0.99 * m for m in mids],
        "asks": [1.01 * m for m in mids],
    }


def test_raw_quotes_become_probabilities():
    ready = vols.prepare_option_chain(EXPIRY, NOW, **columns(), discount=DISCOUNT)
    found = ready.implied_forward
    assert found.forward == ready.chain.forward == pytest.approx(FORWARD, rel=1e-12)
    assert found.low <= found.forward <= found.high and found.strikes == 7
    fit = vols.calibrate_listed_vols("SYN", [ready.chain], quote="USD", butterfly_free=True)
    d = fit.svi.distribution(EXPIRY)
    assert (d.expiry, d.forward) == (EXPIRY, ready.chain.forward)
    s = 0.3 * math.sqrt(YEARS)
    for price in (80.0, 100.0, 125.0):
        z = math.log(price / FORWARD) / s + 0.5 * s
        assert d.probability_below(price) == pytest.approx(cdf(z), abs=1e-6)
        assert d.probability_above(price) == pytest.approx(cdf(-z), abs=1e-6)
        assert d.density(price) == pytest.approx(math.exp(-z * z / 2) / (math.sqrt(math.tau) * s * price), abs=1e-6)
        assert d.quantile(d.probability_below(price)) == pytest.approx(price)
    assert d.probability_between(80.0, 125.0) == pytest.approx(d.probability_below(125.0) - d.probability_below(80.0))
    moments = d.moments()
    assert moments.mean == d.forward
    assert moments.variance == pytest.approx(FORWARD**2 * math.expm1(s * s), rel=1e-4)
    assert moments.skewness > 0 and moments.excess_kurtosis > 0
    assert 80.0 < d.moments_between(80.0, 90.0).mean < 90.0
    assert d.negative_probability() == 0.0


def test_tables_cross():
    smile = vols.SviParameters(0.01, 0.05, -0.4, 0.0, 0.1)
    surface = vols.ListedVolSurface(
        "SYN", [vols.ListedVolSlice(EXPIRY, NOW, FORWARD, smile)], quote="USD")
    d = surface.distribution(EXPIRY)
    grid = d.prices(11, tail=0.01)
    assert (len(grid), grid[0]) == (11, pytest.approx(d.quantile(0.01)))
    table = d.records(grid).to_dict()
    assert table["price"] == grid
    assert table["density"] == [d.density(x) for x in grid]
    assert len(d.records()) == 201
    fan = surface.quantile_records([0.1, 0.9]).to_dict()
    assert fan["price"] == [d.quantile(0.1), d.quantile(0.9)]
    assert fan["expiry_years"] == pytest.approx([YEARS] * 2)
    assert len(surface.quantile_records([0.5], [NOW + DAY, EXPIRY])) == 2


def test_chart_data_reads_into_polars_and_pandas():
    smile = vols.SviParameters(0.01, 0.1, -0.3, 0.0, 0.2)
    surface = vols.ListedVolSurface(
        "SYN", [vols.ListedVolSlice(EXPIRY, NOW, FORWARD, smile)], quote="USD")
    grid = surface.vol_records([90.0, 110.0], [NOW + DAY, EXPIRY])
    assert grid.to_dict()["vol"] == pytest.approx(
        [surface.vol(k, day) for day in (NOW + DAY, EXPIRY) for k in (90.0, 110.0)])
    tables = [
        grid, surface.vol_records(), surface.term_structure(),
        surface.quantile_records([0.1, 0.5, 0.9]), surface.distribution(EXPIRY).records(),
    ]
    for library, export in (("polars", "to_polars"), ("pandas", "to_pandas")):
        pytest.importorskip(library)
        for table in tables:
            frame = getattr(table, export)()
            assert (list(frame.columns), len(frame)) == (table.columns, len(table))


def test_rules_set_quotes_aside_with_a_reason():
    given = columns()
    given["bids"][0] = None
    given["asks"][1] = math.nan
    times = [NOW] * 30
    times[2] = NOW - 5 * DAY
    volumes = [10.0] * 30
    volumes[3] = None
    ready = vols.prepare_option_chain(
        EXPIRY, NOW, **given, times=times, volumes=volumes, max_age=DAY, min_volume=1.0,
        max_relative_spread=0.05, weighting="volume")
    reasons = ready.rejected_records().to_dict()["reason"]
    assert reasons[:4] == ["no bid", "no price", "too old", "too little volume"]
    assert set(reasons[4:]) == {"in the money"}
    assert ready.chain.records().to_dict()["weight"] == [1.0] * (30 - len(reasons))
    only_last = vols.prepare_option_chain(
        EXPIRY, NOW, strikes=[90.0], kinds=["put"], lasts=[2.5], forward=FORWARD)
    assert only_last.implied_forward is None
    assert only_last.chain.records().to_dict()["value"] == [2.5]


def test_refusals():
    with pytest.raises(ValueError, match="bids has 1 values for 2 strikes"):
        vols.prepare_option_chain(EXPIRY, NOW, strikes=[90.0, 95.0], kinds=["put", "put"], bids=[1.0])
    with pytest.raises(ValueError, match="give the forward"):
        vols.prepare_option_chain(EXPIRY, NOW, strikes=[90.0], kinds=["put"], lasts=[1.0])
    with pytest.raises(ValueError, match="puts has 0 values"):
        vols.implied_forward([1.0], [1.0], [])
    forward = vols.implied_forward([95.0, 105.0], [7.0, 2.0], [2.0, 7.0])
    assert forward.forward == 100.0
    smile = vols.SviParameters(0.01, 0.05, -0.4, 0.0, 0.1)
    surface = vols.ListedVolSurface("SYN", [vols.ListedVolSlice(EXPIRY, NOW, FORWARD, smile)], quote="USD")
    with pytest.raises(ValueError, match="between 0 and 1"):
        surface.distribution(EXPIRY).quantile(1.0)
    with pytest.raises(ValueError, match="not after"):
        surface.distribution(NOW)
