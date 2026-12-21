"""FX-swap helpers through the package: an FX swap quotes its fair far rate, a
template dates its calibration instrument from points or an outright, and the collateral ladder
mixes FX swaps and basis swaps into one CSA discount.

The FX-swap helper and the mixed collateral ladder
cross to Python. The swap's fair far rate.
"""

import datetime

import pytest

import helixio as hlx
from helixio.calibration import helpers

from support import flat_curve

D = datetime.date
VAL = D(2026, 1, 1)
DATES = [D(2028, 1, 1), D(2033, 1, 1)]
SPOT = 1.0 / 0.9  # USD per EUR


def held():
    return (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.04, DATES))
        .with_projection("USD-SOFR", flat_curve(VAL, 0.04, DATES))
        .with_projection("EUR-ESTR", flat_curve(VAL, 0.028, DATES))
        .with_fx_rates([("EUR", "USD", SPOT)])
    )


def known():
    return held().with_discount("EUR", flat_curve(VAL, 0.025, DATES), collateral="USD")


def fair_fx(tenor):
    probe = helpers.fx_swap("EUR-USD-FXSWAP", VAL, tenor, spot=SPOT, outright=SPOT)
    return probe.instrument().par_rate(known())


def test_points_and_outright_are_one_quote_and_the_fair_rate_zeroes_the_swap():
    by_points = helpers.fx_swap("EUR-USD-FXSWAP", VAL, "6M", spot=SPOT, points=0.0025)
    by_outright = helpers.fx_swap("EUR-USD-FXSWAP", VAL, "6M", spot=SPOT, outright=SPOT + 0.0025)
    m = known()
    assert by_points.instrument().npv(m) == by_outright.instrument().npv(m)
    assert by_points.quote() == by_outright.quote() and by_points.label() == "6M"
    with pytest.raises(ValueError, match="exactly one"):
        helpers.fx_swap("EUR-USD-FXSWAP", VAL, "6M", spot=SPOT, outright=1.1, points=0.0)
    fair = fair_fx("1Y")
    struck = helpers.fx_swap("EUR-USD-FXSWAP", VAL, "1Y", spot=SPOT, outright=fair)
    assert abs(struck.instrument().npv(m)) < 1e-6
    assert struck.kind() == hlx.calibration.QuoteKind.Par


def test_the_mixed_ladder_pins_one_curve_from_python():
    m = known()
    fx_calibration_instruments = [
        helpers.fx_swap("EUR-USD-FXSWAP", VAL, t, spot=SPOT, outright=fair_fx(t))
        for t in ("1M", "3M", "6M", "1Y")
    ]
    basis_calibration_instruments = []
    for t in ("2Y", "3Y", "5Y"):
        probe = helpers.xccy_basis("EUR-USD-ESTR-SOFR-BASIS", VAL, t, 0.0, fx_rate=SPOT)
        fair = probe.instrument().par_spread(m)
        basis_calibration_instruments.append(helpers.xccy_basis("EUR-USD-ESTR-SOFR-BASIS", VAL, t, fair, fx_rate=SPOT))
    pinned = held().with_curve_helpers(fx_calibration_instruments + basis_calibration_instruments)
    assert pinned.contents().count(("discount", "EUR-CSA-USD")) == 1
    for calibration_instrument in fx_calibration_instruments + basis_calibration_instruments:
        assert abs(calibration_instrument.instrument().npv(pinned)) < 1e-4, calibration_instrument.label()
    # The pinned curve carries its ladder, labelled by the helpers' tenors.
    assert [r.label() for r in fx_calibration_instruments + basis_calibration_instruments] == ["1M", "3M", "6M", "1Y", "2Y", "3Y", "5Y"]
    # The long path takes the mixed ladder too, with the receive projection held.
    out = hlx.calibration.cross_currency(
        VAL, fx_calibration_instruments + basis_calibration_instruments, pay_discount=flat_curve(VAL, 0.04, DATES), pay_projection=flat_curve(VAL, 0.04, DATES), recv_projection=flat_curve(VAL, 0.028, DATES), market=held())
    assert out.calibration_instruments().to_dict()["quote"][:4] == [r.quote() for r in fx_calibration_instruments]
