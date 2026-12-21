"""CalibrationInstrument dates through the package: a day tenor or spot lag walks business
days, as QuantLib reads one, so a curve with a deposit builds on a weekend
month-end and an FX swap dated on a Friday spots on the Tuesday."""

import datetime

import pytest

import helixio as hlx

D = datetime.date

#: Each currency's own-collateral sheet: the overnight deposit and two swaps.
SHEETS = {
    "USD": {"USD-SOFR-DEPO": {"1D": 0.0365}, "USD-SOFR-OIS": {"4Y": 0.0345, "5Y": 0.0350}},
    "EUR": {"EUR-ESTR-DEPO": {"1D": 0.0193}, "EUR-ESTR-OIS": {"4Y": 0.0210, "5Y": 0.0218}},
    "GBP": {"GBP-SONIA-DEPO": {"1D": 0.0372}, "GBP-SONIA-OIS": {"4Y": 0.0355, "5Y": 0.0360}},
}


@pytest.mark.parametrize(
    "key, day",
    [
        # October 2026 ends on a Saturday: its last business day is Friday 30.
        ("USD", D(2026, 10, 30)),
        ("EUR", D(2026, 10, 30)),
        ("GBP", D(2026, 10, 30)),
        # Monday 31 August 2026 is a UK bank holiday.
        ("GBP", D(2026, 8, 28)),
    ],
)
def test_a_curve_with_a_deposit_builds_on_a_weekend_month_end(key, day):
    market = hlx.MarketContext(day).with_recipe_quotes(key, SHEETS[key])
    curve = market.curve(f"discount({key})")
    assert 0.0 < curve.discount(day + datetime.timedelta(days=365)) < 1.0


def test_the_deposit_matures_the_next_business_day():
    calibration_instrument = hlx.calibration.helpers.deposit("USD-SOFR-DEPO", D(2026, 10, 30), "1D", 0.0365)
    assert calibration_instrument.pillar() == D(2026, 11, 2)


def test_an_fx_swap_dated_on_a_friday_spots_on_the_tuesday():
    """QuantLib, on TARGET and the US settlement calendar: T+2 from Friday
    13 November 2026 is Tuesday 17, so 1W is the 24th and 1M the 17 December."""
    friday = D(2026, 11, 13)
    market = (
        hlx.MarketContext(friday)
        .with_fx_rates([("EUR", "USD", 1.0850)])
        .with_recipe_quotes("USD", SHEETS["USD"])
    )
    calibration_instruments = market.recipe_calibration_instruments("EUR-CSA-USD", {"EUR-USD-FXSWAP": {"1W": 1.0855, "1M": 1.0870}})
    assert {r.label(): r.pillar() for r in calibration_instruments} == {"1W": D(2026, 11, 24), "1M": D(2026, 12, 17)}
