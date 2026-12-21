"""A cross-currency swap of the caller's own shape, from Python.

The registry states market conventions, and a cross-currency swap need not
be built on one: a Euribor-against-SOFR swap with the EUR notional
resetting is a template of the caller's own. These hold the Python
crossings: a template built from two indices, each override reaching the
swap, another family refusing by name, and calibration instruments built on a template value.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve

VALUATION = datetime.date(2026, 1, 1)
DATES = [datetime.date(2028, 1, 1), datetime.date(2034, 1, 1)]
EFFECTIVE, TERMINATION = datetime.date(2026, 1, 6), datetime.date(2031, 1, 6)
EUR_NOTIONAL = 90_000_000.0
FX_RATE = 1.0 / 0.9  # USD per EUR
REGISTERED = "EUR-USD-ESTR-SOFR-BASIS"


def _market():
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.04, DATES))
        .with_discount("EUR", flat_curve(VALUATION, 0.025, DATES), collateral="USD")
        .with_projection("USD-SOFR", flat_curve(VALUATION, 0.04, DATES))
        .with_projection("EUR-ESTR", flat_curve(VALUATION, 0.028, DATES))
        .with_projection("EUR-EURIBOR-3M", flat_curve(VALUATION, 0.031, DATES))
        .with_fx_rates([("EUR", "USD", FX_RATE)])
    )


def _value(template, spread=-0.0015):
    swap = template.cross_currency_swap(EFFECTIVE, TERMINATION, notional=EUR_NOTIONAL, fx_rate=FX_RATE, spread=spread)
    return swap.npv(_market())


def test_a_euribor_sofr_swap_is_stated_from_two_indices():
    t = hlx.templates.cross_currency(
        "EUR-USD-EURIBOR-SOFR", "EUR-EURIBOR-3M", "USD-SOFR", collateral="USD-SOFR",
        quoted_leg="EUR", resetting_leg="EUR",
    )
    assert t.code() == "EUR-USD-EURIBOR-SOFR"
    assert t.family() == hlx.templates.get(REGISTERED).family()
    assert t.cross_currency_legs() == [
        ("EUR", "EUR-EURIBOR-3M", "quoted, resetting"),
        ("USD", "USD-SOFR", ""),
    ]
    value = _value(t)
    assert value == value and value != 0.0


def test_each_override_reaches_the_swap():
    registered = hlx.templates.get(REGISTERED)
    base = _value(registered)
    assert registered.cross_currency_legs()[1][2] == "resetting"
    moved = {
        "resetting EUR": registered.with_resetting_leg("EUR"),
        "constant notional": registered.with_resetting_leg(None),
        "Euribor leg": registered.with_leg_index("EUR", "EUR-EURIBOR-3M"),
        "monthly EUR": registered.with_leg_conventions("leg1", frequency="Monthly"),
        "quoted USD": registered.with_quoted_leg("USD"),
        "EUR collateral": registered.with_csa("EUR-ESTR"),
    }
    for name, template in moved.items():
        if name == "EUR collateral":
            # Collateral changes the discount keys, so the swap needs a market
            # it reads; that it asks for a different one is the override
            # reaching the swap.
            swap = template.cross_currency_swap(
                EFFECTIVE, TERMINATION, notional=EUR_NOTIONAL, fx_rate=FX_RATE, spread=-0.0015)
            with pytest.raises(hlx.PricingError):
                swap.npv(_market())
            continue
        assert _value(template) != base, name
    # And overriding leaves the receiver unchanged.
    assert _value(registered) == base


def test_a_leg_is_named_by_side_or_currency():
    registered = hlx.templates.get(REGISTERED)
    by_side = registered.with_leg_conventions("leg2", payment_lag=0)
    by_currency = registered.with_leg_conventions("usd", payment_lag=0)
    assert _value(by_side) == _value(by_currency)
    with pytest.raises(ValueError, match="leg1"):
        registered.with_quoted_leg("GBP")


def test_a_leg_takes_no_fixing_lag():
    """An IBOR coupon fixes as its index says, so a leg has no lag of its own
    to override: the argument is not accepted rather than silently ignored."""
    with pytest.raises(TypeError, match="fixing_lag"):
        hlx.templates.get(REGISTERED).with_leg_conventions("leg1", fixing_lag=0)


def test_another_family_refuses_by_name():
    with pytest.raises(ValueError, match="USD-SOFR-OIS"):
        hlx.templates.get("USD-SOFR-OIS").with_resetting_leg("USD")


def test_an_unpriceable_template_is_refused_where_it_is_built():
    with pytest.raises(ValueError, match="two currencies"):
        hlx.templates.cross_currency("EUR-EUR", "EUR-ESTR", "EUR-EURIBOR-3M", collateral="EUR-ESTR")
    with pytest.raises(ValueError, match="overnight"):
        hlx.templates.cross_currency("X", "EUR-ESTR", "USD-SOFR", collateral="EUR-EURIBOR-3M")
    with pytest.raises(ValueError, match="NOPE"):
        hlx.templates.get(REGISTERED).with_leg_index("EUR", "NOPE")


def test_calibration_instruments_build_on_a_template_value():
    registered = hlx.templates.get(REGISTERED)
    by_code = hlx.calibration.cross_currency_calibration_instruments(
        REGISTERED, VALUATION, ["2Y", "5Y"], [-0.001, -0.002], EUR_NOTIONAL, FX_RATE)
    by_value = hlx.calibration.cross_currency_calibration_instruments(
        registered, VALUATION, ["2Y", "5Y"], [-0.001, -0.002], EUR_NOTIONAL, FX_RATE)
    market = _market()
    for (p1, i1, q1), (p2, i2, q2) in zip(by_code, by_value):
        assert (p1, q1) == (p2, q2)
        assert i1.npv(market) == i2.npv(market)
    resetting = hlx.calibration.cross_currency_calibration_instruments(
        registered.with_resetting_leg("EUR"), VALUATION, ["5Y"], [-0.002], EUR_NOTIONAL, FX_RATE)
    assert resetting[0][1].npv(market) != by_code[1][1].npv(market)


def test_a_term_leg_chooses_its_projection_window():
    euribor = (
        hlx.templates.get(REGISTERED)
        .with_leg_index("EUR", "EUR-EURIBOR-3M")
        .with_leg_conventions("EUR", business_day_convention="Following")
    )
    par = euribor.with_leg_conventions("EUR", projection="accrual_period")
    assert _value(par) != _value(euribor)
    with pytest.raises(ValueError, match="overnight"):
        euribor.with_leg_conventions("USD", projection="accrual_period")


def test_a_deliverable_swap_tables_both_legs_and_a_resetting_one_its_notionals():
    """Each leg's rows in its own currency, every `pv` in the swap's, the column
    summing to the value; a resetting leg's coupons on their reset notionals."""
    plain = hlx.templates.cross_currency(
        "EUR-USD-EURIBOR-SOFR", "EUR-EURIBOR-3M", "USD-SOFR", collateral="USD-SOFR", quoted_leg="EUR",
    ).cross_currency_swap(EFFECTIVE, TERMINATION, notional=EUR_NOTIONAL, fx_rate=FX_RATE, spread=-0.0015)
    market = _market()
    rows = plain.cashflow_records(market).to_dict()
    assert {c for c in rows["currency"]} == {"EUR", "USD"}
    assert set(rows["leg"]) == {0.0, 1.0}
    assert all(c == plain.npv_currency() for c in rows["settlement_currency"])
    assert sum(rows["pv"]) == pytest.approx(plain.npv(market), rel=1e-12)
    resetting = hlx.templates.cross_currency(
        "EUR-USD-EURIBOR-SOFR-MTM", "EUR-EURIBOR-3M", "USD-SOFR", collateral="USD-SOFR",
        quoted_leg="EUR", resetting_leg="EUR",
    ).cross_currency_swap(EFFECTIVE, TERMINATION, notional=EUR_NOTIONAL, fx_rate=FX_RATE, spread=-0.0015)
    # The resetting EUR leg's coupons on their reset notionals, the exchanges
    # between them, and the column still the swap's value.
    reset = resetting.cashflow_records(market).to_dict()
    eur = [n for c, k, n in zip(reset["currency"], reset["kind"], reset["notional"])
           if c == "EUR" and k != "Exchange"]
    assert len(set(eur)) == len(eur) > 1
    assert "Exchange" in reset["kind"]
    assert sum(reset["pv"]) == pytest.approx(resetting.npv(market), rel=1e-12)


def test_a_leg_is_stated_on_an_index_value():
    """A term index the registry never carried floats a leg: its coupons fix
    on the index's own calendar and lag, and project under its code."""
    index = hlx.Index.ibor("TEST", "USD", "3M", "ACT/360", hlx.Calendar("EVERYDAY"), 0, "None", False)
    t = hlx.templates.cross_currency("EUR-USD-TEST", "EUR-EURIBOR-3M", index, collateral="USD-SOFR", quoted_leg="EUR")
    assert t.cross_currency_legs() == [("EUR", "EUR-EURIBOR-3M", "quoted"), ("USD", "USD-TEST-3M", "")]
    swap = t.cross_currency_swap(EFFECTIVE, TERMINATION, notional=EUR_NOTIONAL, fx_rate=FX_RATE, spread=0.0)
    market = _market().with_projection(index, flat_curve(VALUATION, 0.045, DATES))
    table = swap.cashflow_records(market).to_dict()
    usd = [i for i, c in enumerate(table["currency"]) if c == "USD" and table["kind"][i] == "Ibor"]
    assert usd and all(table["fixing_date"][i] == table["accrual_start"][i] for i in usd)
    # The same leg reached through `with_leg_index`.
    swapped = hlx.templates.cross_currency("EUR-USD-TEST", "EUR-EURIBOR-3M", "USD-SOFR", collateral="USD-SOFR", quoted_leg="EUR")
    assert swapped.with_leg_index("USD", index).cross_currency_legs() == t.cross_currency_legs()
    with pytest.raises(ValueError, match="UK-RPI"):
        hlx.templates.cross_currency("NO", "EUR-EURIBOR-3M", hlx.Index("UK-RPI"), collateral="USD-SOFR")


# --- a fixed leg stated by its currency ----------------------------------------


def _fixed_usd_template():
    """EURIBOR 3M on EUR against a fixed USD leg, collateralised in EUR:
    USD annual ACT/ACT.ISDA rolled Following on
    TARGET."""
    return hlx.templates.cross_currency(
        "EUR-USD-EURIBOR-FIXED", "EUR-EURIBOR-3M", "USD", collateral="EUR-EONIA", quoted_leg="USD",
    ).with_leg_conventions(
        "USD", frequency="1Y", day_count="ACT/ACT.ISDA", business_day_convention="Following",
        calendar=hlx.Calendar("EUTA"),
    )


def _fixed_market():
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", flat_curve(VALUATION, 0.025, DATES))
        .with_discount("USD", flat_curve(VALUATION, 0.04, DATES), collateral="EUR")
        .with_projection("EUR-EURIBOR-3M", flat_curve(VALUATION, 0.031, DATES))
        .with_fx_rates([("USD", "EUR", 0.9)])
    )


def test_a_leg_is_fixed_by_its_currency():
    t = _fixed_usd_template()
    assert t.cross_currency_legs() == [("EUR", "EUR-EURIBOR-3M", ""), ("USD", "", "quoted")]
    swap = t.cross_currency_swap(
        EFFECTIVE, TERMINATION, notional=11_000_000, fx_rate=10 / 11, fixed_rate=0.02,
    )
    table = swap.cashflow_records(_fixed_market()).to_dict()
    rows = [dict(zip(table, values)) for values in zip(*table.values())]
    usd = [r for r in rows if r["currency"] == "USD" and r["kind"] == "Fixed"]
    eur = [r for r in rows if r["currency"] == "EUR" and r["kind"] == "Ibor"]
    assert len(usd) == 5 and len(eur) == 20
    assert all(r["rate"] == 0.02 and r["notional"] == 11_000_000 for r in usd)
    assert all(r["notional"] == pytest.approx(10_000_000) for r in eur)
    # Annual on ACT/ACT.ISDA rolled Following: the 2028 coupon spans a leap day.
    assert usd[2]["accrual_end"] == datetime.date(2029, 1, 8)
    assert usd[2]["year_fraction"] == pytest.approx((361 / 366) + (7 / 365), abs=1e-12)
    final = [r for r in rows if r["kind"] == "Redemption" and r["payment_date"] == usd[-1]["payment_date"]]
    assert sorted(r["currency"] for r in final) == ["EUR", "USD"]
    assert swap.npv_currency() == "USD"
    assert float(swap.npv(_fixed_market())) == pytest.approx(sum(table["pv"]), rel=1e-12)


def test_the_defaults_stand_where_nothing_is_refined():
    t = hlx.templates.cross_currency("EUR-USD-TEST", "EUR-EURIBOR-3M", "USD", collateral="EUR-EONIA", quoted_leg="USD")
    swap = t.cross_currency_swap(EFFECTIVE, TERMINATION, notional=1_000_000, fx_rate=0.9, fixed_rate=0.02)
    usd = [c for c in swap.legs()[1].coupons() if c.kind() == "Fixed"]
    assert len(usd) == 5
    # Annual, Modified Following on New York: 6 January 2029 is a Saturday.
    assert usd[2].payment_date() == datetime.date(2029, 1, 8)
    assert usd[0].year_fraction() == pytest.approx(365 / 365)


def test_the_wrong_quote_and_an_unknown_code_are_refused():
    with pytest.raises(ValueError, match="fixed and takes fixed_rate="):
        _fixed_usd_template().cross_currency_swap(EFFECTIVE, TERMINATION, notional=1e6, fx_rate=0.9, spread=0.0)
    with pytest.raises(ValueError, match="\"XXX\".*not a currency"):
        hlx.templates.cross_currency("NO", "EUR-EURIBOR-3M", "XXX", collateral="EUR-EONIA")


def test_each_leg_is_on_its_side_and_values_to_its_leg_npvs_row():
    swap = _fixed_usd_template().cross_currency_swap(
        EFFECTIVE, TERMINATION, notional=11_000_000, fx_rate=10 / 11, fixed_rate=0.02,
    )
    market = _fixed_market()
    rows = swap.leg_npvs(market).to_dict()
    legs = swap.legs()
    assert [leg.direction().code() for leg in legs] == ["pay", "receive"]
    for leg in legs:
        row = rows["ccy"].index(leg.currency())
        assert leg.npv(market) == pytest.approx(rows["npv_local"][row], rel=1e-12)
    # A resetting leg comes back for its schedule and refuses to be valued.
    resetting = hlx.templates.get("EUR-USD-ESTR-SOFR-BASIS").cross_currency_swap(
        EFFECTIVE, TERMINATION, notional=1e6, fx_rate=1.1, spread=0.0,
    )
    usd = next(leg for leg in resetting.legs() if leg.currency() == "USD")
    assert len(usd.coupons()) > 0
    with pytest.raises(ValueError, match="leg_npvs"):
        usd.npv(market)
