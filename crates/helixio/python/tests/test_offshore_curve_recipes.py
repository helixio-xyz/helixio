"""The offshore (NDF-implied) discount through the package: a KRW NDF sheet
binds under `KRW-CSA-USD` and reprices, and an NDS values on the market it
marks.

An offshore discount curve calibrates from NDF
calibration instruments in Python. The recipe is NDF-only.
"""

import datetime
import math

import helixio as hlx

from support import flat_curve

D = datetime.date
VAL = D(2026, 10, 6)
DATES = [D(2028, 1, 1), D(2040, 1, 1)]
SPOT = 1385.0


def df(zero, date):
    return math.exp(-zero * (date - VAL).days / 365.0)


def base():
    return (
        hlx.MarketContext(VAL)
        .with_discount("USD", flat_curve(VAL, 0.042, DATES))
        .with_projection("KRW-CD-3M", flat_curve(VAL, 0.029, DATES))
        .with_fx_rates([("USD", "KRW", SPOT)])
    )


def test_the_krw_ndf_sheet_binds_and_reprices():
    m = base()
    tenors = ["1M", "3M", "6M", "1Y"]
    # Quote at the spot first to read each calibration instrument's pillar, then at the truth.
    probe = m.recipe_calibration_instruments("KRW-CSA-USD", {"KRW-USD-NDF": {t: SPOT for t in tenors}})
    sheet = {
        "KRW-USD-NDF": {
            t: SPOT * df(0.042, r.pillar()) / df(0.031, r.pillar()) for t, r in zip(tenors, probe)
        }
    }
    calibration_instruments = m.recipe_calibration_instruments("KRW-CSA-USD", sheet)
    assert [r.pillar() for r in calibration_instruments] == [r.pillar() for r in probe]
    marked = m.with_recipe_quotes("KRW-CSA-USD", sheet)
    for calibration_instrument in calibration_instruments:
        assert abs(calibration_instrument.instrument().npv(marked)) < 1e-9
    # An NDS values on the market the sheet marked.
    nds = hlx.templates.get("KRW-CD-NDS").nds(VAL, "2Y", notional=1e10, fixed_rate=0.03, side="receiver")
    assert math.isfinite(nds.npv(marked))


def test_the_offshore_recipe_is_ndf_only():
    rows = hlx.MarketContext(VAL).recipes()
    keys = list(rows["key"])
    assert "KRW-CSA-USD" in keys and "THB-CSA-USD" not in keys
