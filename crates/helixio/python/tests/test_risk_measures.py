"""Named risk measures through the package: presets by asset class, the scale a
row is reported in, and the measures a book can answer.
"""

import pytest

import helixio as hlx

from support import on

from test_par_basis import _book, _calibrated, _market
from test_products_rates import VALUATION

CLASSES = ("rates", "credit", "fx", "inflation", "equity")


def _setup():
    return _book(), _market(_calibrated())


def test_presets_and_spellings_mix_and_agree():
    book, market = _setup()
    table = on(book, market).report([hlx.risk.NPV, hlx.risk.rates.PAR_LADDER, "delta:rate:par:ladder:bp"])
    rows = table.to_rows()
    named = [r for r in rows[1:] if r[0] == "PAR_LADDER"]
    assert len(named) == 8, "both requests are keyed PAR_LADDER"
    first, second = named[:4], named[4:]
    assert all(r[3] == "bp" for r in named)
    assert [r[2] for r in first] == [r[2] for r in second]


def test_a_preset_default_follows_the_route():
    book, market = _setup()
    named = on(book, market).report([hlx.risk.rates.PAR_LADDER])
    spelled = on(book, market).report(["delta:rate:par:ladder"])
    assert set(named["scale"]) == {"bp"} and set(spelled["scale"]) == {"unit"}
    for n, s in zip(named["value"], spelled["value"]):
        assert n == s * 1e-4
    # A preset's name as a string asks through the preset.
    assert on(book, market).report(["PAR_LADDER"])["value"] == named["value"]


def test_a_bumped_preset_is_refused_with_its_method():
    book, market = _setup()
    with pytest.raises(ValueError, match=r'credit_bumps\("recovery"\)'):
        on(book, market).report([hlx.risk.credit.RECOVERY_BUMPED])


def test_the_delta_agrees_with_the_scenario_at_every_scale():
    book, market = _setup()
    unit = on(book, market).report(["delta:rate"])["value"][0]
    dv01 = on(book, market).report([hlx.risk.rates.DV01])["value"][0]
    assert dv01 == unit * 1e-4
    up = on(book, market).under(hlx.Scenario("up").shift("rate", 0.0001)).npv()
    down = on(book, market).under(hlx.Scenario("down").shift("rate", -0.0001)).npv()
    assert dv01 == pytest.approx((up - down) / 2, rel=1e-6)


def test_a_class_module_lists_its_class():
    for cls in CLASSES:
        module = getattr(hlx.risk, cls)
        assert module.__all__, cls
        for name in module.__all__:
            preset = getattr(module, name)
            assert isinstance(preset, hlx.risk.Preset)
            assert preset.name == name == str(preset)
            assert preset.asset_class.code() == cls
    assert hlx.risk.NPV.asset_class is None


def test_the_catalogue_is_the_core_table():
    catalogue = hlx.risk.catalogue()
    assert catalogue.columns == ["name", "class", "measure", "scale", "how", "requires"]
    expected = ["NPV"]
    for cls in CLASSES:
        expected += getattr(hlx.risk, cls).__all__
    assert catalogue["name"] == expected
    row = dict(zip(catalogue["name"], catalogue.to_rows()))
    assert row["PAR_LADDER"] == (
        "PAR_LADDER", "rates", "delta:rate:par:ladder", "bp", "report", "a calibrated ladder",
    )
    assert row["RECOVERY_QUOTE_HELD"][4] == 'credit_bumps("recovery-quote-held")'


def test_a_swap_books_measures():
    book, market = _setup()
    names = book.available_measures()["name"]
    assert "DV01" in names and "PAR_LADDER" in names
    assert not any(n.startswith(("CS01", "FX_", "INF01")) for n in names)
    # Against a calibrated market every listed risk-pass measure reports.
    listed = on(book, market).available_measures()
    runnable = [n for n, how in zip(listed["name"], listed["how"]) if how == "report"]
    on(book, market).report(runnable)


def test_a_bare_market_drops_the_par_measures():
    book, _ = _setup()
    calibration = _calibrated()
    pillars = [(d, 0.97) for d in calibration.calibration_instruments()["pillar"]]
    built = hlx.curves.DiscountCurve(VALUATION, pillars)
    bare = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", built)
        .with_projection("EUR-ESTR", built)
    )
    names = on(book, bare).available_measures()["name"]
    assert "PAR_LADDER" not in names and "PAR_DV01" not in names
    assert "DV01_LADDER" in names


def test_a_scaled_book_reports_per_basis_point():
    book, market = _setup()
    plain = on(book, market).report(["delta:rate"])
    scaled = on(book.scaled(hlx.risk.Scales(rate="bp")), market).report(["delta:rate"])
    assert scaled["value"][0] == plain["value"][0] * 1e-4
    assert scaled["scale"] == ["bp"]
    # The measure's own scale wins over the book's.
    own = on(book.scaled(hlx.risk.Scales(rate="bp")), market).report([hlx.risk.rates.DV01.per("unit")])
    assert own["scale"] == ["unit"] and own["measure"] == ["DV01"]


def test_scales_refuse_unknown_kinds_and_scales():
    with pytest.raises(ValueError, match="quantity kind"):
        hlx.risk.Scales(banana="bp")
    with pytest.raises(ValueError, match="volpt"):
        hlx.risk.Scales(rate="furlong")
    assert hlx.risk.Scales(vol="volpt").get("vol") == "volpt"
    assert hlx.risk.Scales().get("rate") is None


def test_a_frame_reads_at_a_scale():
    book, market = _setup()
    frame = on(book, market).risk()
    unit = frame.read("rate", basis="par", aggregation="ladder")
    bp = frame.read("rate", basis="par", aggregation="ladder", scale="bp")
    assert bp["value"] == [v * 1e-4 for v in unit["value"]]
    assert bp["value"] == on(book, market).report([hlx.risk.rates.PAR_LADDER])["value"]


def test_a_ladder_row_reads_by_tenor_and_keeps_its_curve():
    """A calibration instrument quoted at a tenor is labelled by it;
    the curve and pillar date are columns appended after `scale`, so a
    four-way positional reading is unchanged."""
    import datetime

    valuation = datetime.date(2026, 1, 2)
    quotes = {"1Y": 0.0230, "2Y": 0.0245, "5Y": 0.0262, "10Y": 0.0280}
    calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", valuation, quotes)
    curve = hlx.calibration.curve(valuation, calibration_instruments).curve()
    market = hlx.MarketContext(valuation).with_discount("EUR", curve).with_projection("EUR-ESTR", curve)
    swap = hlx.templates.get("EUR-ESTR-OIS").vanilla_swap(valuation, "5Y", fixed_rate=0.025, notional=1e7, side="receiver")
    table = on(hlx.Book().add("t1", swap, 1.0), market).report([hlx.risk.NPV, hlx.risk.rates.PAR_LADDER])
    assert table.columns == ["measure", "label", "value", "scale", "curve", "date"]
    for measure, label, value, scale in [row[:4] for row in table.to_rows()]:
        assert isinstance(value, float) and scale in ("unit", "bp")
    rows = table.to_dict()
    ladder = [i for i, m in enumerate(rows["measure"]) if m == "PAR_LADDER"]
    assert [rows["label"][i] for i in ladder] == list(quotes)
    assert all(rows["curve"][i] == "discount(EUR)" for i in ladder)
    assert [rows["date"][i] for i in ladder] == [r.pillar() for r in calibration_instruments]
    npv_row = rows["measure"].index("NPV")
    assert rows["label"][npv_row] == "npv" and rows["curve"][npv_row] == "" and rows["date"][npv_row] is None
