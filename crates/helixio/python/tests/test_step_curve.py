"""Step curves from meeting helpers through the package: a meeting-dated OIS is
an overnight swap over one window, its calibration instrument carries the deciding meeting as
its pillar's identity, a turn calibration instrument carries its window start, the ladder solves
into a step curve whose risk reads per decision, and any scheme but
log-linear is refused.

The policy path and the turn solve, the forward is
piecewise constant, risk reads per decision. The
meeting OIS and the two helpers cross. The fixture is a step-forward ladder
on this API: a path of FOMC decisions, a year-end turn worth 40bp, and a swap
behind them.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on, risk_pair
from helixio.calibration import helpers

D = datetime.date
VAL = D(2026, 3, 2)
T = "USD-SOFR-MeetingOIS"
FOMC = [D(2026, 3, 18), D(2026, 4, 29), D(2026, 6, 17), D(2026, 7, 29), D(2026, 9, 16), D(2026, 10, 28), D(2026, 12, 9)]
DEC_TO_TURN = (D(2026, 12, 10), D(2026, 12, 31))
TURN = (D(2026, 12, 31), D(2027, 1, 4))
# The known curve: a continuous forward per 365 days over the segment ending at
# each pillar — the effective dates the decisions open their windows on, the
# business day after each FOMC decision — 4.25% stepping down to 3.75% over
# the year, +40bp over the turn.
SEGMENTS = [
    (D(2026, 4, 30), 0.0425), (D(2026, 6, 18), 0.0425), (D(2026, 7, 30), 0.0400), (D(2026, 9, 17), 0.0400),
    (D(2026, 10, 29), 0.0375), (D(2026, 12, 10), 0.0375), (D(2026, 12, 31), 0.0375), (D(2027, 1, 4), 0.0415),
]


def known_market():
    swap = helpers.swap("USD-SOFR-OIS", VAL, "2Y", 0.04)
    pillars, log_df, previous = [], 0.0, VAL
    for date, forward in SEGMENTS + [(swap.pillar(), 0.0375)]:
        log_df -= forward * (date - previous).days / 365.0
        pillars.append((date, math.exp(log_df)))
        previous = date
    curve = hlx.curves.DiscountCurve(VAL, pillars)
    return hlx.MarketContext(VAL).with_discount("USD", curve).with_projection("USD-SOFR", curve)


def fair(calibration_instrument, market):
    return calibration_instrument.instrument().par_rate(market)


def ladder(market):
    calibration_instruments = [helpers.meeting(T, VAL, n, fair(helpers.meeting(T, VAL, n, 0.0), market)) for n in range(1, 7)]
    calibration_instruments.append(helpers.meeting(T, VAL, DEC_TO_TURN, fair(helpers.meeting(T, VAL, DEC_TO_TURN, 0.0), market)))
    calibration_instruments.append(helpers.turn(T, *TURN, fair(helpers.turn(T, *TURN, 0.0), market)))
    calibration_instruments.append(helpers.swap("USD-SOFR-OIS", VAL, "2Y", fair(helpers.swap("USD-SOFR-OIS", VAL, "2Y", 0.0), market)))
    return calibration_instruments


def forward(curve, a, b):
    return math.log(curve.discount(a) / curve.discount(b)) / ((b - a).days / 365.0)


# --- the product ---------------------------------------------------------------


def test_a_meeting_ois_is_located_three_ways_and_refused_by_name():
    by_ordinal = hlx.products.meeting_ois(T, D(2026, 10, 1), 1, fixed_rate=0.04)
    dates = dict(by_ordinal.contract_dates())
    # The 28 October decision opens its window on the 29th and the 9 December
    # decision closes it on the 10th: effective dates, not decision days.
    assert dates["effective"] == D(2026, 10, 29) and dates["termination"] == D(2026, 12, 10)
    by_date = hlx.products.meeting_ois(T, D(2026, 10, 1), D(2026, 10, 28), fixed_rate=0.04)
    by_pair = hlx.products.meeting_ois(T, D(2026, 10, 1), (D(2026, 10, 29), D(2026, 12, 10)), fixed_rate=0.04)
    boe = dict(hlx.products.meeting_ois("GBP-SONIA-MeetingOIS", D(2026, 10, 5), 1, fixed_rate=0.04).contract_dates())
    assert boe["effective"] == D(2026, 11, 5) and boe["termination"] == D(2026, 12, 17), "Bank Rate moves on the day"
    assert by_date.contract_dates() == by_pair.contract_dates() == by_ordinal.contract_dates()
    assert by_ordinal.product().code() == "OvernightIndexedSwap"
    with pytest.raises(ValueError, match="no meeting"):
        hlx.products.meeting_ois(T, D(2026, 10, 1), 10, fixed_rate=0.04)
    with pytest.raises(ValueError, match="meeting OIS"):
        hlx.products.meeting_ois("USD-SOFR-OIS", D(2026, 10, 1), 1, fixed_rate=0.04)
    with pytest.raises(TypeError, match="pair"):
        hlx.products.meeting_ois(T, D(2026, 10, 1), "next", fixed_rate=0.04)
    with pytest.raises(ValueError, match="does not run forward"):
        helpers.turn(T, TURN[1], TURN[0], 0.04)


def test_the_par_rate_zeroes_the_swap_and_the_table_pays_two_days_after_the_window():
    m = known_market()
    probe = hlx.products.meeting_ois(T, VAL, 3, fixed_rate=0.0)
    rate = probe.par_rate(m)
    # Jun 18 → Jul 30 sits on the 4.00% (continuous, per 365 days) segment:
    # the compounded overnight on ACT/360 is that to the conversion.
    assert rate == pytest.approx(0.04 * 360 / 365, abs=2e-4)
    struck = hlx.products.meeting_ois(T, VAL, 3, fixed_rate=rate)
    assert abs(struck.npv(m)) < 1e-9
    table = struck.cashflow_records(m).to_dict()
    # Both rows pay two business days after the window end — Thursday 30 July
    # to Monday 3 August — as a SOFR OIS pays.
    assert len(table["kind"]) == 2 and set(table["payment_date"]) == {D(2026, 8, 3)}


# --- the calibration instruments and the solve -----------------------------------------------------


def test_meeting_and_turn_calibration_instruments_are_labelled_by_what_decides_them():
    calibration_instruments = ladder(known_market())
    assert [r.label() for r in calibration_instruments[:2]] == ["FED 2026-03-18", "FED 2026-04-29"]
    assert calibration_instruments[6].label() == "FED 2026-12-09" and calibration_instruments[7].label() == "turn 2026-12-31"
    assert calibration_instruments[8].label() == "2Y"
    assert all(r.kind() == hlx.calibration.QuoteKind.Par for r in calibration_instruments)
    assert calibration_instruments[0].pillar() == D(2026, 4, 30), "the pillar is the window end, the identity the decision"


def test_the_fomc_path_and_the_turn_solve_into_a_step_curve():
    known = known_market()
    calibration_instruments = ladder(known)
    market = hlx.MarketContext(VAL).with_curve_helpers(calibration_instruments)
    curve = market.curve("discount(USD)")
    assert curve.knot_tags() == ["meeting:FED"] * 7 + ["turn", "anon"]
    assert market.curve("projection(USD-SOFR)").knot_tags() == curve.knot_tags()
    for calibration_instrument in calibration_instruments:
        assert abs(calibration_instrument.instrument().npv(market)) < 1e-9, calibration_instrument.label()
    # The solve recovers the known curve at every pillar.
    for date, _ in SEGMENTS:
        assert curve.discount(date) == pytest.approx(known.curve("discount(USD)").discount(date), abs=1e-12)
    # Constant between decisions, moving only on them: 4.00% inside the June
    # window, 3.75% either side of the turn, +40bp over it.
    assert forward(curve, D(2026, 6, 20), D(2026, 6, 21)) == pytest.approx(0.0400, abs=1e-9)
    assert forward(curve, D(2026, 7, 20), D(2026, 7, 21)) == pytest.approx(0.0400, abs=1e-9)
    before = forward(curve, D(2026, 12, 10), D(2026, 12, 30))
    turn = forward(curve, *TURN)
    after = forward(curve, D(2027, 1, 5), D(2027, 2, 5))
    assert turn - before == pytest.approx(0.0040, abs=1e-9) and turn - after == pytest.approx(0.0040, abs=1e-9)
    # The long path hands back the same step curve.
    solved = hlx.calibration.curve(VAL, calibration_instruments).curve()
    assert solved.knot_tags() == curve.knot_tags()
    assert solved.discount(D(2027, 1, 4)) == curve.discount(D(2027, 1, 4))


def test_another_scheme_is_refused_by_name():
    calibration_instruments = ladder(known_market())
    with pytest.raises(ValueError, match="log-linear") as refused:
        hlx.MarketContext(VAL).with_curve_helpers(calibration_instruments, interpolation="monotoneconvex")
    assert "onotone" in str(refused.value)
    # A plain ladder under the same scheme is untouched by the rule.
    plain = [helpers.swap("USD-SOFR-OIS", VAL, t, r) for t, r in [("1Y", 0.04), ("2Y", 0.041)]]
    market = hlx.MarketContext(VAL).with_curve_helpers(plain, interpolation="monotoneconvex")
    assert market.curve("discount(USD)").knot_tags() is None


def test_risk_reads_per_decision_and_the_ladder_labels_by_meeting():
    calibration_instruments = ladder(known_market())
    market = hlx.MarketContext(VAL).with_curve_helpers(calibration_instruments)
    path = hlx.Book()
    for i, calibration_instrument in enumerate(calibration_instruments):
        path = path.add(f"R{i}", calibration_instrument.instrument(), 1e6)
    _, risk = risk_pair(path, market)
    inputs = risk.to_dict()["input"]
    for date in FOMC:
        assert f"projection(USD-SOFR) FED meeting {date}" in inputs, inputs
    assert "projection(USD-SOFR) turn 2026-12-31" in inputs
    assert "discount(USD) turn 2026-12-31" in inputs
    # The par ladder labels its columns by bank and meeting date, `turn`, and tenor.
    rows = on(path, market).report([hlx.risk.rates.PAR_LADDER]).to_dict()
    assert rows["label"] == [r.label() for r in calibration_instruments]
    # A one-window swap's par risk is on its own window alone.
    june = hlx.Book().add("JUN", calibration_instruments[2].instrument(), 1e6)
    rows = on(june, market).report([hlx.risk.rates.PAR_LADDER]).to_dict()
    carrying = [label for label, value in zip(rows["label"], rows["value"]) if abs(value) > 1e-6]
    assert carrying == ["FED 2026-06-17"]


# --- the payment-date node ---------------------------------------------------------


def test_a_meeting_template_may_node_at_the_payment_date():
    """A meeting-dated swap may node at its payment date; the option moves
    the pillar by the payment lag and nothing else."""
    lagged = hlx.templates.get(T).with_meeting_node("payment_date")
    window = (D(2026, 10, 29), D(2026, 12, 10))
    by_default = helpers.meeting(T, D(2026, 10, 5), window, 0.04)
    by_payment = helpers.meeting(lagged, D(2026, 10, 5), window, 0.04)
    assert by_default.pillar() == D(2026, 12, 10)
    assert by_payment.pillar() == D(2026, 12, 14), "two business days after the window"
    assert by_payment.label() == by_default.label() == "FED 2026-10-28"
    back = lagged.with_meeting_node("window_end")
    assert helpers.meeting(back, D(2026, 10, 5), window, 0.04).pillar() == D(2026, 12, 10)
    with pytest.raises(ValueError, match="window_end"):
        helpers.turn(lagged, *TURN, 0.04)
    with pytest.raises(ValueError, match="meeting node"):
        hlx.templates.get("USD-SOFR-OIS").with_meeting_node("payment_date")
    with pytest.raises(ValueError, match="payment_date"):
        hlx.templates.get(T).with_meeting_node("settlement")
