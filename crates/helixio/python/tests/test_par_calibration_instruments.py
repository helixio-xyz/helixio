"""A swap ladder's par calibration instruments from a template and a tenor-to-quote mapping.

The calibration instruments `calibration.par_calibration_instruments` builds are the
calibration instruments every test here built by hand, each carrying the tenor it was quoted at — the template's swap per tenor, noded
at its final payment — and the calibrated curve reprices them.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

D = datetime.date
VALUATION = D(2026, 1, 2)
QUOTES = {"1Y": 0.0230, "2Y": 0.0245, "5Y": 0.0262, "10Y": 0.0280}


def by_hand(code: str, quotes: dict[str, float], notional: float = 1.0):
    t = hlx.templates.get(code)
    calibration_instruments = []
    for tenor, quote in quotes.items():
        swap = t.vanilla_swap(VALUATION, tenor, fixed_rate=quote, notional=notional, side="receiver")
        calibration_instruments.append((swap.final_payment_date(), swap, quote))
    return sorted(calibration_instruments, key=lambda r: r[0])


def test_the_calibration_instruments_equal_the_hand_built_ladder():
    calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, QUOTES)
    hand = by_hand("EUR-ESTR-OIS", QUOTES)
    assert [(r.pillar(), r.quote()) for r in calibration_instruments] == [(p, q) for p, _, q in hand]
    # Each calibration instrument carries the tenor it was quoted at, which labels its column.
    assert [r.tenor() for r in calibration_instruments] == list(QUOTES)
    assert all(r.kind() == hlx.calibration.QuoteKind.Par for r in calibration_instruments)
    pillars = [D(2028, 1, 1), D(2040, 1, 1)]
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.025, pillars))
        .with_projection("EUR-ESTR", flat_curve(VALUATION, 0.025, pillars))
    )
    for r, (_, b, _) in zip(calibration_instruments, hand):
        a = r.instrument()
        assert a.npv(m) == b.npv(m)
        assert a.contract_dates() == b.contract_dates()


def test_the_calibrated_curve_reprices_its_calibration_instruments():
    calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, QUOTES)
    curve = hlx.calibration.curve(VALUATION, calibration_instruments).curve()
    m = hlx.MarketContext(VALUATION).with_discount("EUR", curve).with_projection("EUR-ESTR", curve)
    for r in calibration_instruments:
        pillar, swap, quote = r.pillar(), r.instrument(), r.quote()
        assert pillar == swap.final_payment_date()
        assert abs(swap.npv(m)) < 1e-6
        # the default solve stops at a 1e-8 residual, which is a few 1e-12 in the par rate
        assert abs(swap.par_rate(m) - quote) < 1e-9


def test_quotes_out_of_order_come_back_in_pillar_order_and_pairs_are_accepted():
    shuffled = {"10Y": 0.0280, "1Y": 0.0230, "5Y": 0.0262, "2Y": 0.0245}
    calibration_instruments = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, shuffled)
    pillars = [r.pillar() for r in calibration_instruments]
    assert pillars == sorted(pillars)
    assert [r.tenor() for r in calibration_instruments] == ["1Y", "2Y", "5Y", "10Y"], "the tenor travels with its calibration instrument"
    as_pairs = hlx.calibration.par_calibration_instruments("EUR-ESTR-OIS", VALUATION, list(shuffled.items()))
    assert [(r.pillar(), r.quote()) for r in as_pairs] == [(r.pillar(), r.quote()) for r in calibration_instruments]


def test_a_template_value_and_a_notional_are_taken():
    sofr = hlx.templates.get("USD-SOFR-OIS")
    a = hlx.calibration.par_calibration_instruments(sofr, VALUATION, {"2Y": 0.0425}, notional=10_000_000.0)
    b = hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VALUATION, {"2Y": 0.0425}, 10_000_000.0)
    assert a[0].pillar() == b[0].pillar() and a[0].quote() == b[0].quote() == 0.0425
    pillars = [D(2028, 1, 1), D(2030, 1, 1)]
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, pillars))
        .with_projection("USD-SOFR", flat_curve(VALUATION, 0.04, pillars))
    )
    assert a[0].instrument().npv(m) == b[0].instrument().npv(m)
    # a customised template dates its calibration instruments by its own conventions: a longer
    # payment lag moves the final payment, and with it the pillar
    moved = hlx.calibration.par_calibration_instruments(sofr.with_payment_lag(5), VALUATION, {"2Y": 0.0425})
    assert moved[0].pillar() > a[0].pillar()


def test_a_ladder_that_cannot_be_built_is_refused_by_name():
    with pytest.raises(ValueError, match="EUR-EURIBOR-3M-FRA") as e:
        hlx.calibration.par_calibration_instruments("EUR-EURIBOR-3M-FRA", VALUATION, {"5Y": 0.01})
    assert "swap" in str(e.value)
    with pytest.raises(ValueError, match="NO-SUCH"):
        hlx.calibration.par_calibration_instruments("NO-SUCH-TEMPLATE", VALUATION, {"5Y": 0.01})
    with pytest.raises(ValueError, match="5X"):
        hlx.calibration.par_calibration_instruments("USD-SOFR-OIS", VALUATION, {"5X": 0.04})
