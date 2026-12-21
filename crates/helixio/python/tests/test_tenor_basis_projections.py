"""A recipe projecting 6M EURIBOR off the 3M curve and the 3s6s basis, from Python.

The recipe is stated as data, a `RecipeSpec`, with the basis template named
as the 6M projection's source, as a swap strip would be.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date
AS_OF = D(2026, 10, 2)
TENORS = ["1Y", "2Y", "3Y", "5Y", "10Y", "30Y"]
ESTR = [0.0215, 0.0222, 0.0230, 0.0245, 0.0270, 0.0290]
EURIBOR_3M = [0.0240, 0.0248, 0.0256, 0.0270, 0.0294, 0.0312]
BASIS = [0.0009, 0.0009, 0.0009, 0.0008, 0.0005, -0.0002]
BASIS_TEMPLATE = "EUR-EURIBOR-3M-6M-BASIS"


def six_month_swap():
    return hlx.templates.get("EUR-EURIBOR-6M-IRS").swap(AS_OF).with_fixed_rate(0.027).build()


def book():
    return hlx.Book().add("6M", six_month_swap(), 1.0)


class Recipes:
    """A recipe source answering the one EUR recipe."""

    def __init__(self, projection):
        self.projection = projection

    def recipes(self, ask):
        return [hlx.curves.RecipeSpec("EUR", "EUR", [("swaps", "EUR-ESTR-OIS")], self.projection)]


BASIS_RECIPE = {
    "ESTR": "telescoping",
    "EUR-EURIBOR-3M": "EUR-EURIBOR-3M-IRS",
    "EUR-EURIBOR-6M": BASIS_TEMPLATE,
}


def sheet():
    return {
        "EUR-ESTR-OIS": dict(zip(TENORS, ESTR)),
        "EUR-EURIBOR-3M-IRS": dict(zip(TENORS, EURIBOR_3M)),
        BASIS_TEMPLATE: dict(zip(TENORS, BASIS)),
    }


def test_the_market_quoted_3s6s_is_a_template():
    t = hlx.templates.get(BASIS_TEMPLATE)
    assert t.family() == hlx.templates.TemplateFamily.parse("tenor basis swap")
    end = D(2031, 10, 6)
    swap = t.tenor_basis_swap(D(2026, 10, 6), end, notional=1e7, spread=0.0008)
    # The spread is on the 3M leg: naming it moves nothing.
    same = t.tenor_basis_swap(
        D(2026, 10, 6), end, notional=1e7, spread=0.0008, spread_leg="EUR-EURIBOR-3M"
    )
    assert swap.final_payment_date() == same.final_payment_date()


def test_a_spec_builds_6m_euribor_off_the_basis():
    market = hlx.MarketContext(AS_OF).with_recipes_from(book(), Recipes(BASIS_RECIPE))
    assert market.recipe("EUR").own_strip("EUR-EURIBOR-6M") == BASIS_TEMPLATE
    marked = market.with_recipe_quotes("EUR", sheet())
    for calibration_instrument in marked.recipe_calibration_instruments("EUR", {BASIS_TEMPLATE: sheet()[BASIS_TEMPLATE]}):
        assert abs(calibration_instrument.instrument().npv(marked)) < 1e-6
    assert math.isfinite(six_month_swap().npv(marked))


def test_a_basis_without_its_other_leg_is_refused():
    lonely = {"ESTR": "telescoping", "EUR-EURIBOR-6M": BASIS_TEMPLATE}
    with pytest.raises(ValueError, match="quoted against EUR-EURIBOR-3M"):
        hlx.curves.RecipeSpec("EUR", "EUR", [("swaps", "EUR-ESTR-OIS")], lonely).to_recipe()
