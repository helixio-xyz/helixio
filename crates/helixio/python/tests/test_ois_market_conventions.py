"""The binding reads the OIS conventions: a NOK swap drafted from its
template pays two Oslo business days after each period ends (Norges Bank ARR
guide, December 2021)."""

import datetime

import helixio as hlx

VAL = datetime.date(2026, 10, 5)


def test_a_nok_swap_pays_two_oslo_days_after_each_period():
    sheet = {"NOK-NOWA-OIS": {"1Y": 0.042, "2Y": 0.040, "5Y": 0.038, "7Y": 0.0385}}
    market = hlx.MarketContext(VAL).with_recipe_quotes("NOK", sheet)
    swap = (
        hlx.templates.get("NOK-NOWA-OIS").swap(VAL)
        .with_maturity("5Y").with_notional(100e6).with_side("payer").with_fixed_rate(0.04)
        .build()
    )
    flows = swap.cashflow_records(market).to_dict()
    oslo = hlx.Calendar("NOOS")
    rows = [(end, pay) for end, pay in zip(flows["accrual_end"], flows["payment_date"]) if end and pay]
    assert rows, "the swap has coupons"
    for end, pay in rows:
        assert pay == oslo.add_business_days(end, 2), f"the coupon ending {end} pays two Oslo days later"


def test_an_sgd_swap_drafts_semi_annually_on_sora_and_its_recipe_ships():
    """SGD-SORA-OIS pays semi-annually from 1Y, two Singapore business days after
    each period (SC-STS confirmation template, February 2020; ABS SORA Market
    Compendium, November 2021), and SGD ships an OIS-only recipe on it."""
    sheet = {"SGD-SORA-OIS": {"1Y": 0.020, "2Y": 0.021, "5Y": 0.022}}
    market = hlx.MarketContext(VAL).with_recipe_quotes("SGD", sheet)
    swap = (
        hlx.templates.get("SGD-SORA-OIS").swap(VAL)
        .with_maturity("2Y").with_notional(100e6).with_side("payer").with_fixed_rate(0.02)
        .build()
    )
    flows = swap.cashflow_records(market).to_dict()
    singapore = hlx.Calendar("SGSI")
    for kind in ("Fixed", "Overnight"):
        rows = [
            (start, end, pay)
            for k, start, end, pay in zip(
                flows["kind"], flows["accrual_start"], flows["accrual_end"], flows["payment_date"]
            )
            if k == kind
        ]
        assert len(rows) == 4, f"the {kind} leg pays four semi-annual coupons over 2Y"
        for start, end, pay in rows:
            assert 180 <= (end - start).days <= 186, f"the {kind} period from {start} is six months"
            assert pay == singapore.add_business_days(end, 2), f"the coupon ending {end} pays two Singapore days later"

    recipe = market.recipe("SGD")
    assert recipe is not None
    segments = recipe.discount_segments().to_dict()
    assert (segments["role"], segments["template"]) == (["swaps"], ["SGD-SORA-OIS"])
    assert recipe.projection_indices() == ["SORA"] and recipe.telescopes("SORA")
