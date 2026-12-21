"""The par basis through the package: a calibrated curve carries its ladder,
pinning it carries it into the market, and a report can be read in the quotes a
desk trades rather than the ones a curve stores.
"""

import datetime


import pytest

import helixio as hlx

from support import NOTIONAL, on
from test_products_rates import ESTR, SPOT, VALUATION, ladder


def _calibrated():
    return hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR))


def _market(calibration):
    curve = calibration.curve()
    return hlx.MarketContext(datetime.date(2026, 1, 2)).with_discount("EUR", curve).with_projection("EUR-ESTR", curve)


def _book():
    swap = hlx.products.vanilla_swap(
        "EUR", SPOT, datetime.date(2033, 1, 6), fixed_rate=0.025, index="EUR-ESTR", notional=NOTIONAL, side="receiver"
    )
    return hlx.Book().add("t1", swap, 1.0)


def test_a_calibration_carries_the_ladder_it_solved():
    calibration = _calibrated()
    calibration_instruments = calibration.calibration_instruments()
    assert len(calibration_instruments) == len(ESTR)
    assert calibration_instruments["quote"] == list(ESTR)
    jacobian = calibration.jacobian()
    assert len(jacobian) == calibration.curve().parameter_count()
    assert all(len(row) == len(calibration_instruments) for row in jacobian)


def test_pinning_a_solved_curve_carries_its_ladder_and_a_built_one_does_not():
    calibration = _calibrated()
    book = _book()
    rows = on(book, _market(calibration)).report(["delta:rate:par:ladder"])
    assert len(rows) == len(ESTR), "one row per calibration instrument of the ladder"

    pillars = [(d, 0.97) for d in calibration.calibration_instruments()["pillar"]]
    built = hlx.curves.DiscountCurve(VALUATION, pillars)
    bare = hlx.MarketContext(VALUATION).with_discount("EUR", built).with_projection("EUR-ESTR", built)
    with pytest.raises(hlx.RiskError) as excinfo:
        on(book, bare).report(["delta:rate:par:ladder"])
    assert "EUR" in str(excinfo.value)


def test_a_report_row_carries_the_label_that_distinguishes_it():
    book, market = _book(), _market(_calibrated())
    rows = on(book, market).report(["npv", "delta:rate", "delta:rate:par:ladder"])
    # A row is `measure, label, value, scale, curve, date`; the first four are
    # where they always were, so a positional reading takes `row[:4]`.
    triples = [row[:4] for row in rows.to_rows()]
    # The spellings name presets' points, so the rows are keyed by the names.
    singles = [(m, label) for m, label, _, _ in triples if m in ("NPV", "DV01")]
    assert [label for _, label in singles] == ["npv", "dv01"]
    ladder_rows = [(label, v) for m, label, v, _ in triples if m == "PAR_LADDER"]
    assert len(ladder_rows) == len(ESTR)
    assert all(label for label, _ in ladder_rows), "every ladder row is labelled"
    assert len({label for label, _ in ladder_rows}) == len(ESTR), "labels are distinct"


def test_the_par_ladder_and_the_zero_total_are_different_numbers():
    # Both are the book's rate exposure; they are parallel moves in different
    # coordinates, so their sums differ. Neither is a tolerance on the other.
    book, market = _book(), _market(_calibrated())
    rows = on(book, market).report(["delta:rate", "delta:rate:par:ladder"])
    triples = [row[:4] for row in rows.to_rows()]
    zero = next(v for m, _, v, _ in triples if m == "DV01")
    par = sum(v for m, _, v, _ in triples if m == "PAR_LADDER")
    assert zero != 0.0
    assert abs(par - zero) > 1e-3 * abs(zero)


def test_records_are_named_parallel_columns():
    book, market = _book(), _market(_calibrated())
    records = on(book, market).report(["npv", "delta:rate:par:bucketed"])
    assert records.columns == ["measure", "label", "value", "scale", "curve", "date"]
    lengths = {len(records[c]) for c in records.columns}
    assert len(lengths) == 1, "every column has the same length"
    assert lengths.pop() == len(records), "the table's length is its row count"
    assert records["measure"][0] == "NPV"
    # No preset names a par-bucketed rate reading, so its rows keep the spelling.
    assert set(records["measure"][1:]) == {"delta:rate:par:bucketed"}


def test_one_pass_read_several_ways():
    calibration = _calibrated()
    market = _market(calibration)
    book = _book()
    frame = on(book, market).risk()
    assert frame.valuation_date() == datetime.date(2026, 1, 2)
    npv = on(book, market).npv()
    assert frame.npv() == npv
    # The zero total is the report's delta, to the bit.
    total = frame.read("rate")["value"][0]
    reported = on(book, market).report(["delta:rate"])["value"][0]
    assert total == reported
    # By curve and bucketed both sum to the total.
    by_curve = frame.read("rate", "zero", "by_curve")
    assert abs(sum(by_curve["value"]) - total) < 1e-9 * max(1.0, abs(total))
    bucketed = frame.read("rate", aggregation="bucketed")
    assert abs(sum(bucketed["value"]) - total) < 1e-9 * max(1.0, abs(total))
    # So do the caller's own edges, each bucket labelled by the edge it runs to.
    edged = frame.read("rate", buckets=["18M", hlx.dates.Period("3Y")])
    assert abs(sum(edged["value"]) - total) < 1e-9 * max(1.0, abs(total))
    assert set(edged["label"]) <= {"18M", "3Y", "3Y+"}
    with pytest.raises(hlx.RiskError, match="rising"):
        frame.read("rate", buckets=["2Y", "1Y"])
    assert frame.read("rate", aggregation="bucketed", buckets=["18M", "3Y"]).to_rows() == edged.to_rows()
    with pytest.raises(ValueError, match="bucketed aggregation"):
        frame.read("rate", aggregation="by_curve", buckets=["18M"])
    # The par ladder is the report's par ladder, row for row.
    ladder_rows = frame.read("rate", "par", "ladder")
    reported_ladder = on(book, market).report(["delta:rate:par:ladder"])
    assert ladder_rows["value"] == reported_ladder["value"]
    assert len(ladder_rows["value"]) == len(ESTR)
    assert set(frame.read("rate").to_dict()) == {"label", "curve", "date", "value"}
    assert len(frame.risk()["value"]) > 0
    with pytest.raises(ValueError, match="basis"):
        frame.read("rate", "spot")
    with pytest.raises(ValueError, match="aggregation"):
        frame.read("rate", "zero", "by-tenor")
    built = hlx.curves.DiscountCurve(VALUATION, [(d, 0.97) for d in calibration.calibration_instruments()["pillar"]])
    bare = hlx.MarketContext(VALUATION).with_discount("EUR", built).with_projection("EUR-ESTR", built)
    with pytest.raises(hlx.RiskError):
        on(book, bare).risk().read("rate", "par")


# --- the ladder through calibration dependencies -------------------------------
#
# A curve solved against another carries columns on
# that curve's quotes, and the par reading lands on them.

from test_products_rates import EURIBOR_3M


def _bumped(quotes, j, h):
    out = list(quotes)
    out[j] += h
    return out


def _dual_market(estr_quotes, e3m_quotes):
    estr = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", estr_quotes))
    e3m = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-EURIBOR-3M", e3m_quotes), discount=estr.curve())
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", estr.curve())
        .with_projection("EUR-ESTR", estr.curve())
        .with_projection("EUR-EURIBOR-3M", e3m.curve())
    )


def _e3m_book():
    swap = hlx.products.vanilla_swap(
        "EUR", SPOT, datetime.date(2033, 1, 6), fixed_rate=0.025, index="EUR-EURIBOR-3M", notional=NOTIONAL, side="receiver"
    )
    return hlx.Book().add("e3m", swap, 1.0)


def test_a_dual_curve_ladder_lands_on_the_discount_quotes_through_the_re_solve():
    book = _e3m_book()
    rows = on(book, _dual_market(ESTR, EURIBOR_3M)).report(["delta:rate:par:ladder"]).to_dict()
    assert len(rows["value"]) == 2 * len(ESTR), "one row per calibration instrument of either curve"
    by_curve = {}
    for curve, value in zip(rows["curve"], rows["value"]):
        by_curve.setdefault(curve, []).append(value)
    assert set(by_curve) == {"discount(EUR)", "projection(EUR-EURIBOR-3M)"}
    h = 1e-4
    value = lambda estr_q, e3m_q: on(book, _dual_market(estr_q, e3m_q)).npv()
    for j in range(len(ESTR)):
        revalued = (value(_bumped(ESTR, j, h), EURIBOR_3M) - value(_bumped(ESTR, j, -h), EURIBOR_3M)) / (2 * h)
        reported = by_curve["discount(EUR)"][j]
        assert abs(reported - revalued) <= 1e-4 * max(abs(reported), abs(revalued), 1.0), (j, reported, revalued)
        revalued = (value(ESTR, _bumped(EURIBOR_3M, j, h)) - value(ESTR, _bumped(EURIBOR_3M, j, -h))) / (2 * h)
        reported = by_curve["projection(EUR-EURIBOR-3M)"][j]
        assert abs(reported - revalued) <= 1e-4 * max(abs(reported), abs(revalued), 1.0), (j, reported, revalued)


def test_a_solved_discount_records_a_flippable_dependency_and_a_built_one_does_not():
    estr = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-ESTR", ESTR))
    solved = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-EURIBOR-3M", EURIBOR_3M), discount=estr.curve())
    book = _e3m_book()
    # EURIBOR discounts the book and ESTR is pinned only as a projection it
    # never reads, so every ESTR row arrives through the dependency alone.
    market = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", solved.curve())
        .with_projection("EUR-EURIBOR-3M", solved.curve())
        .with_projection("EUR-ESTR", estr.curve())
    )
    rows = on(book, market).report(["delta:rate:par:ladder"]).to_dict()
    assert rows["curve"].count("projection(EUR-ESTR)") == len(ESTR)

    built = hlx.curves.DiscountCurve(VALUATION, [(d, 0.97) for d in estr.calibration_instruments()["pillar"]])
    over_built = hlx.calibration.curve(VALUATION, ladder("EUR", "EUR-EURIBOR-3M", EURIBOR_3M), discount=built)
    bare = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", over_built.curve())
        .with_projection("EUR-EURIBOR-3M", over_built.curve())
        .with_projection("EUR-ESTR", built)
    )
    with pytest.raises(hlx.NoLadderError, match="carries no ladder"):
        on(book, bare).report(["delta:rate:par:ladder"])
    zero = on(book, bare).report(["delta:rate:zero:ladder"])
    assert len(zero) > 0


# A EUR/USD basis swap discounted on an EUR-under-USD curve solved from basis
# swaps against solved SOFR and ESTR curves: the finding that motivated the
# dependency columns. Before them the ESTR rows read the whole annuity.
XCCY_TENORS = ["1Y", "2Y", "3Y", "5Y", "7Y", "10Y"]
USD_OIS = dict(zip(XCCY_TENORS, [0.0420, 0.0405, 0.0400, 0.0400, 0.0405, 0.0410]))
EUR_OIS = dict(zip(XCCY_TENORS, [0.0240, 0.0220, 0.0215, 0.0220, 0.0230, 0.0240]))
BASIS = dict(zip(XCCY_TENORS, [-0.0008, -0.0010, -0.0012, -0.0014, -0.0016, -0.0018]))
EURUSD = 1.05


def _xccy_market(usd_q, eur_q, basis_q):
    usd_t, eur_t = hlx.templates.get("USD-SOFR-OIS"), hlx.templates.get("EUR-ESTR-OIS")
    x_t = hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS-NR")
    usd = hlx.calibration.curve(VALUATION, hlx.calibration.par_calibration_instruments(usd_t, VALUATION, usd_q), market=hlx.MarketContext(VALUATION)).curve()
    eur = hlx.calibration.curve(VALUATION, hlx.calibration.par_calibration_instruments(eur_t, VALUATION, eur_q), market=hlx.MarketContext(VALUATION)).curve()
    market = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", usd)
        .with_projection("USD-SOFR", usd)
        .with_discount("EUR", eur)
        .with_projection("EUR-ESTR", eur)
        .with_fx_rates([("EUR", "USD", EURUSD)])
    )
    calibration_instruments = hlx.calibration.cross_currency_calibration_instruments(x_t, VALUATION, XCCY_TENORS, [basis_q[t] for t in XCCY_TENORS], 1.0, EURUSD)
    eur_in_usd = hlx.calibration.cross_currency(VALUATION, calibration_instruments, pay_discount=usd, pay_projection=usd, recv_projection=eur, market=market).curve()
    return market.with_discount("EUR", eur_in_usd, collateral="USD")


def _xccy_book():
    # Seven years, off every pillar, paying ESTR less 10bp: the termination is
    # the unadjusted date, as the template's own calibration instruments state theirs.
    swap = hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS-NR").with_csa("USD").cross_currency_swap(
        SPOT, datetime.date(2033, 1, 6), notional=NOTIONAL, fx_rate=EURUSD, spread=-0.0010, direction="pay"
    )
    return hlx.Book().add("xccy", swap, 1.0)


def test_a_basis_swap_on_a_collateral_curve_reads_small_estr_risk_and_large_basis_risk():
    book = _xccy_book()
    rows = on(book, _xccy_market(USD_OIS, EUR_OIS, BASIS)).report(["delta:rate:par:ladder:bp"]).to_dict()
    by_curve = {}
    for curve, value in zip(rows["curve"], rows["value"]):
        by_curve.setdefault(curve, []).append(value)
    assert set(by_curve) == {"discount(USD)", "discount(EUR)", "discount(EUR-CSA-USD)"}
    assert all(len(v) == len(XCCY_TENORS) for v in by_curve.values())
    h = 1e-4
    value = lambda u, e, b: on(book, _xccy_market(u, e, b)).npv()
    # The trade matures on the 7Y calibration instrument, so that bucket carries the annuity.
    j = XCCY_TENORS.index("7Y")
    for curve, bump in (
        ("discount(EUR)", lambda s: value(USD_OIS, {**EUR_OIS, "7Y": EUR_OIS["7Y"] + s}, BASIS)),
        ("discount(EUR-CSA-USD)", lambda s: value(USD_OIS, EUR_OIS, {**BASIS, "7Y": BASIS["7Y"] + s})),
        ("discount(USD)", lambda s: value({**USD_OIS, "7Y": USD_OIS["7Y"] + s}, EUR_OIS, BASIS)),
    ):
        revalued = (bump(h) - bump(-h)) / (2 * h) * 1e-4
        reported = by_curve[curve][j]
        assert abs(reported - revalued) <= 1e-4 * max(abs(reported), abs(revalued), 1.0), (curve, reported, revalued)
    # The ESTR exposure is a residual of the basis exposure, not its mirror.
    assert abs(by_curve["discount(EUR)"][j]) < 0.05 * abs(by_curve["discount(EUR-CSA-USD)"][j])
