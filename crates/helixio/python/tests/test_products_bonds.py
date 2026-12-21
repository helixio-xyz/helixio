"""The bond families through the package: the callable under Hull–White, the
credit-tagged bullet, the floating-rate note, the linker, the bond forward and
the total return swap — at the figures the Rust tie-outs pin.

Three products on one bond; a pin is
immutable-by-copy; a store accessor is the passive instantiation.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import REFERENCE, flat_curve

D = datetime.date


def test_the_callable_ties_out():
    valuation = D(2026, 1, 1)
    bond = hlx.products.fixed_rate_bond("USD", valuation, D(2031, 1, 1), coupon=0.06, frequency="Annual", day_count="30/360")
    assert bond.maturity() == D(2031, 1, 1) and bond.coupon() == 0.06 and bond.face() == 100.0
    callable_ = hlx.products.callable_bond(bond, [{"date": D(2028, 6, 15), "price": 100.0, "kind": "call"}])
    assert callable_.product().code() == "CallableBond"
    assert dict(callable_.market_data_needs())["hull_white"] == "USD"
    discount = flat_curve(valuation, 0.045, [D(2028, 1, 1), D(2033, 1, 1)])
    # Issued at valuation, nothing has accrued: the value per 100 is clean.
    for sigma, clean in [(0.005, 103.185017), (0.012, 102.692541), (0.030, 100.608686)]:
        m = hlx.MarketContext(REFERENCE).with_discount("USD", discount).with_hull_white("USD", 0.03, sigma)
        assert abs(callable_.npv(m) - clean) < 5e-6, sigma
    bullet = hlx.products.callable_bond(bond, [])
    m = hlx.MarketContext(REFERENCE).with_discount("USD", discount).with_hull_white("USD", 0.03, 0.012)
    assert abs(bullet.npv(m) - 106.104509) < 5e-6
    # Without the parameters the seam refuses, naming the label.
    with pytest.raises(hlx.PricingError):
        callable_.npv(hlx.MarketContext(REFERENCE).with_discount("USD", discount))
    with pytest.raises(ValueError, match="callability kind"):
        hlx.products.callable_bond(bond, [{"date": D(2028, 6, 15), "price": 100.0, "kind": "exercise"}])
    # American between the dates: worth no more than Bermudan on them; one
    # date is the Bermudan call.
    dates = [{"date": D(2027, 6, 15), "price": 100.0, "kind": "call"}, {"date": D(2028, 6, 15), "price": 100.0, "kind": "call"}, {"date": D(2029, 6, 15), "price": 100.0, "kind": "call"}]
    bermudan = hlx.products.callable_bond(bond, dates).npv(m)
    american = hlx.products.callable_bond(bond, dates, exercise="american").npv(m)
    assert american < bermudan < bullet.npv(m)
    assert hlx.products.callable_bond(bond, dates[1:2], exercise="american").npv(m) == callable_.npv(m)
    with pytest.raises(ValueError, match="american"):
        hlx.products.callable_bond(bond, dates, exercise="european")


def test_the_risky_bullet_ties_out():
    valuation = D(2026, 1, 1)
    face = 1_000_000.0
    bond = hlx.products.fixed_rate_bond("USD", valuation, D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360", face=face)
    tagged = hlx.products.callable_bond(bond, [], issuer="ACME/SeniorUnSec/XR14/USD")
    assert ("credit_entity", "ACME/SeniorUnSec/XR14/USD") in tagged.market_data_needs()
    discount = hlx.curves.DiscountCurve(
        valuation,
        [
            (D(2031, 1, 1), math.exp(-0.030 * (D(2031, 1, 1) - valuation).days / 365.0)),
            (D(2037, 1, 1), math.exp(-0.032 * (D(2037, 1, 1) - valuation).days / 365.0)),
        ],
    )

    def survival(hazard: float) -> hlx.curves.SurvivalCurve:
        return hlx.curves.SurvivalCurve(
            valuation, [(D(2026 + i, 1, 1), math.exp(-hazard * i)) for i in range(1, 13)]
        )

    base = hlx.MarketContext(valuation).with_discount("USD", discount)
    default_free = hlx.products.callable_bond(bond, []).npv(base.with_hull_white("USD", 0.03, 0.0))
    assert abs(default_free - 1_089_314.782021523) < 1e-6
    risky = base.with_credit_curve("ACME/SeniorUnSec/XR14/USD", survival(0.02), 0.40)
    assert abs(tagged.npv(risky) - 1_029_833.7590603186) < 1e-6
    # The bullet's own spelling is the same instrument.
    assert bond.issued_by("ACME/SeniorUnSec/XR14/USD").npv(risky) == tagged.npv(risky)
    assert abs(tagged.npv(base.with_credit_curve("ACME/SeniorUnSec/XR14/USD", survival(0.10), 0.40)) - 841_195.175787262) < 1e-6
    assert abs(tagged.npv(base.with_credit_curve("ACME/SeniorUnSec/XR14/USD", survival(0.02), 0.90)) - 1_074_073.4697667107) < 1e-6
    spread = hlx.products.callable_bond(bond, [], issuer="ACME/SeniorUnSec/XR14/USD", security_spread="CORP1")
    assert abs(spread.npv(risky.with_security_spread("CORP1", hlx.curves.SpreadCurve.flat(valuation, 0.0050))) - 1_007_074.1320083189) < 1e-6
    # The accessor is the passive instantiation: e^{-h t} on ACT/365F.
    s = hlx.curves.SurvivalCurve.flat_hazard(valuation, 0.02)
    t = (D(2029, 6, 1) - valuation).days / 365.0
    assert s.survival(D(2029, 6, 1)) == pytest.approx(math.exp(-0.02 * t), rel=1e-15)


def test_the_floating_rate_note_ties_out():
    face = 1_000_000.0
    note = hlx.products.floating_rate_note("EUR-EURIBOR-3M", D(2026, 1, 15), D(2031, 1, 15), quoted_margin=0.0025, face=face)
    assert note.product().code() == "FloatingRateNote"
    assert ("projection", "EUR-EURIBOR-3M") in note.market_data_needs()
    for valuation, fixings, reference in [
        # Each coupon over the index's own window (ISDA 2006 s7.1).
        (D(2026, 1, 15), [("EUR-EURIBOR-3M", D(2026, 1, 13), 0.030)], 1_011_806.618256146),
        (D(2026, 1, 16), [("EUR-EURIBOR-3M", D(2026, 1, 13), 0.030)], 1_011_889.7838616665),
        (D(2026, 4, 16), [("EUR-EURIBOR-3M", d, 0.030) for d in (D(2026, 1, 13), D(2026, 4, 13))], 1_011_352.3629173491),
    ]:
        curve = flat_curve(valuation, 0.03, [D(2032, 1, 1)])
        m = hlx.MarketContext(valuation).with_discount("EUR", curve).with_projection("EUR-EURIBOR-3M", curve)
        if fixings:
            m = m.with_fixings(fixings)
        assert abs(note.npv(m) - reference) < 5e-4, valuation
    with pytest.raises(ValueError, match="term index"):
        hlx.products.floating_rate_note("EUR-ESTR", D(2026, 1, 15), D(2031, 1, 15), quoted_margin=0.0025, face=face)
    with pytest.raises(ValueError, match="known"):
        hlx.products.floating_rate_note("EUR-NOTHING-3M", D(2026, 1, 15), D(2031, 1, 15), quoted_margin=0.0025, face=face)


def test_the_linker_ties_out():
    valuation, maturity = D(2026, 7, 1), D(2036, 1, 15)
    linker = hlx.products.inflation_linked_bond(
        "USD", "USCPI", base_index=250.0, real_coupon=0.01875, lag_months=3, frequency="SemiAnnual", day_count="ACT/ACT.ICMA", face=100.0, issue=D(2026, 1, 15), maturity=maturity
    )
    assert linker.product().code() == "InflationLinkedBond"
    assert ("inflation", "USCPI") in linker.market_data_needs()
    discount = flat_curve(valuation, 0.04, [maturity])

    def inflation(growth: float) -> hlx.curves.InflationCurve:
        return hlx.curves.InflationCurve(
            valuation,
            [(D(2026 + i, 1, 1), 250.0 * (1.0 + growth) ** (i - 0.5)) for i in range(12)],
        )

    for growth, reference in [
        (-0.02, 82.59263599657875),
        (0.0, 83.83680627482957),
        (0.02, 99.00014186476804),
        (0.05, 126.71974973273981),
    ]:
        m = hlx.MarketContext(datetime.date(2026, 7, 1)).with_discount("USD", discount).with_inflation_curve("USCPI", inflation(growth))
        assert abs(linker.npv(m) - reference) < 1e-9, growth
    unfloored = hlx.products.inflation_linked_bond(
        "USD", "USCPI", base_index=250.0, real_coupon=0.01875, lag_months=3, frequency="SemiAnnual", day_count="ACT/ACT.ICMA", face=100.0, issue=D(2026, 1, 15), maturity=maturity,
        redemption_floor=False,
    )
    m = hlx.MarketContext(valuation).with_discount("USD", discount).with_inflation_curve("USCPI", inflation(-0.03))
    assert abs(linker.npv(m) - 82.01749927194635) < 1e-9
    assert abs(unfloored.npv(m) - 65.205538440296) < 1e-9
    # A fixing on the lagged date is read first.
    fixed = m.with_fixings([("USCPI", D(2026, 4, 15), 400.0)])
    growth2 = hlx.MarketContext(valuation).with_discount("USD", discount).with_inflation_curve("USCPI", inflation(0.02))
    assert abs(linker.npv(growth2.with_fixings([("USCPI", D(2026, 4, 15), 400.0)])) - 99.56572031109219) < 1e-9
    assert fixed.with_fixings([("USCPI", D(2026, 4, 1), 400.0)]) is not None
    # The accessor is the passive instantiation.
    curve = inflation(0.02)
    assert curve.index_level(D(2027, 1, 1)) == pytest.approx(250.0 * 1.02**0.5, rel=1e-15)
    with pytest.raises(ValueError, match="interpolation"):
        hlx.curves.InflationCurve(valuation, [(D(2027, 1, 1), 250.0)], level_interpolation="cubic")


def test_the_bond_forward_and_the_total_return_swap_tie_out():
    bond = hlx.products.fixed_rate_bond("USD", D(2025, 5, 15), D(2033, 8, 15), coupon=0.04, frequency="SemiAnnual", day_count="ACT/ACT.ICMA")
    valuation = D(2026, 7, 1)
    dates = [valuation + datetime.timedelta(days=730), valuation + datetime.timedelta(days=4380)]
    m1 = hlx.MarketContext(datetime.date(2026, 7, 1)).with_discount("USD", flat_curve(valuation, 0.042, dates))
    forward = hlx.products.bond_forward(bond, notional=1_000_000.0, strike=99.0, forward_date=D(2026, 9, 30), settlement_date=D(2026, 9, 30), repo_key="UST-5Y")
    assert forward.product().code() == "BondForward"
    assert ("repo", "UST-5Y") in forward.market_data_needs()
    # The pin is immutable-by-copy: m2 values, m1 still refuses.
    m2 = m1.with_repo_curve("UST-5Y", flat_curve(valuation, 0.03, dates))
    with pytest.raises(hlx.PricingError, match="UST-5Y"):
        forward.npv(m1)
    long = forward.npv(m2)
    short = hlx.products.bond_forward(bond, notional=1_000_000.0, strike=99.0, forward_date=D(2026, 9, 30), settlement_date=D(2026, 9, 30), repo_key="UST-5Y", position="short")
    assert short.npv(m2) == -long
    # A higher repo rate raises the forward price, so the long gains.
    dearer = m1.with_repo_curve("UST-5Y", flat_curve(valuation, 0.05, dates))
    assert forward.npv(dearer) > long
    # One `ForwardPayoff` row at settlement, worth the npv.
    (payoff,) = forward.cashflow_records(m2).to_rows()
    row = dict(zip(forward.cashflow_records(m2).columns, payoff))
    assert row["kind"] == "ForwardPayoff" and row["payment_date"] == D(2026, 9, 30)
    assert math.isclose(row["pv"], long, rel_tol=1e-14)
    price = hlx.bonds.forward_price(bond, m2, D(2026, 9, 30), "dirty", repo_key="UST-5Y")
    # A clean strike nets the accrued at the forward date.
    strike = 99.0 + bond.accrued(D(2026, 9, 30))
    assert math.isclose(row["amount"], (price - strike) * 1_000_000.0 / 100.0, rel_tol=1e-12)
    (short_row,) = short.cashflow_records(m2).to_dict()["pv"]
    assert short_row == -row["pv"]
    with pytest.raises(ValueError):
        hlx.products.bond_forward(bond, notional=1.0, strike=99.0, forward_date=D(2026, 9, 30), settlement_date=valuation, repo_key="UST-5Y")

    trs_bond = hlx.products.fixed_rate_bond("USD", D(2026, 1, 1), D(2031, 1, 1), coupon=0.05, frequency="Annual", day_count="30/360")
    resets = [
        D(2026, 1, 1), D(2026, 4, 1), D(2026, 7, 1), D(2026, 10, 1),
        D(2027, 1, 1), D(2027, 4, 1), D(2027, 7, 1), D(2027, 10, 1),
        D(2028, 1, 3), D(2028, 4, 3), D(2028, 7, 3), D(2028, 10, 2),
        D(2029, 1, 1),
    ]
    valuation = D(2026, 1, 1)
    dates = [valuation + datetime.timedelta(days=730), valuation + datetime.timedelta(days=4380)]
    m = (
        hlx.MarketContext(REFERENCE)
        .with_discount("USD", flat_curve(valuation, 0.03, dates))
        .with_repo_curve("UST-5Y", flat_curve(valuation, 0.035, dates))
    )

    def trs(margin: float) -> hlx.Instrument:
        return hlx.products.bond_total_return_swap(
            trs_bond, notional=1_000_000.0, initial_price=100.0, reset_schedule=resets, repo_key="UST-5Y", funding_margin=margin
        )

    swap = trs(0.004)
    assert swap.product().code() == "BondTotalReturnSwap"
    assert abs(swap.npv(m) - 99_147.3995) < 1e-3
    assert abs(swap.par_spread(m) * 1e4 - 381.8368) < 1e-3
    for margin, reference in [(0.0, 110_749.1235), (0.01, 81_744.8135), (0.04, -5_268.1164)]:
        assert abs(trs(margin).npv(m) - reference) < 1e-3, margin
    payer = hlx.products.bond_total_return_swap(
        trs_bond, notional=1_000_000.0, initial_price=100.0, reset_schedule=resets, repo_key="UST-5Y", side="payer", funding_margin=0.004
    )
    assert payer.npv(m) == -swap.npv(m)
    with pytest.raises(ValueError):
        hlx.products.bond_total_return_swap(trs_bond, notional=1.0, initial_price=100.0, reset_schedule=[valuation], repo_key="UST-5Y")


def test_a_bullet_tables_its_schedule_and_a_shaped_bond_refuses():
    """The bullet hands out its schedule as a leg, so its
    cashflow table is its coupons and one redemption and the `pv` column is
    its value; a call schedule or an issuer tag makes the bond worth other than
    its leg and the table refuses by name."""
    valuation = D(2026, 1, 1)
    face = 1_000_000.0
    bond = hlx.products.fixed_rate_bond("USD", D(2024, 1, 15), D(2030, 1, 15), coupon=0.05, frequency="Annual", day_count="30/360", face=face)
    market = hlx.MarketContext(valuation).with_discount("USD", flat_curve(valuation, 0.03, [D(2031, 1, 1), D(2037, 1, 1)]))
    bullet = hlx.products.callable_bond(bond, [])
    legs = bullet.legs()
    assert legs is not None and len(legs) == 1
    table = bullet.cashflow_records(market).to_dict()
    assert table["kind"].count("Redemption") == 1 and table["kind"].count("Fixed") == 5
    assert table["payment_date"][-1] == D(2030, 1, 15) and table["amount"][-1] == face
    assert sum(table["pv"]) == pytest.approx(bullet.npv(market), rel=1e-12)
    # The street accrual: a full annual period is the coupon exactly.
    assert table["amount"][0] == pytest.approx(face * 0.05, abs=1e-9)
    # An amortiser pays principal down where its profile steps.
    amortising = hlx.products.callable_bond(bond.with_amortisation([1.0, 1.0, 0.75, 0.75, 0.5, 0.25]), [])
    rows = amortising.cashflow_records(market).to_dict()
    assert rows["kind"].count("Redemption") == 4
    assert sum(rows["pv"]) == pytest.approx(amortising.npv(market), rel=1e-12)
    # A call schedule prices on the lattice; a tag prices risky. Neither is a table.
    called = hlx.products.callable_bond(bond, [{"date": D(2028, 1, 15), "price": 100.0, "kind": "call"}])
    with pytest.raises(hlx.PricingError, match="CallableBond"):
        called.cashflow_records(market.with_hull_white("USD", 0.03, 0.01))
    tagged = hlx.products.callable_bond(bond, [], issuer="ACME/SeniorUnSec/XR14/USD")
    with pytest.raises(hlx.PricingError, match="CallableBond"):
        tagged.cashflow_records(market)


def test_a_note_carries_its_cap_and_floor():
    """A capped note is the note less a cap on
    its own coupons, priced off the cap vol surface; a tagged note with a cap
    refuses, and a capped note has no cashflow table."""
    valuation = D(2026, 1, 1)
    issue, maturity = D(2026, 1, 15), D(2028, 1, 15)
    curve = flat_curve(valuation, 0.03, [D(2031, 1, 1), D(2037, 1, 1)])
    m = (
        hlx.MarketContext(valuation)
        .with_discount("EUR", curve)
        .with_projection("EUR-EURIBOR-3M", curve)
        .with_cap_vols("EUR", hlx.vols.RateVolSurface([1.0], [0.25], [[0.008]]))
    )
    plain = hlx.products.floating_rate_note("EUR-EURIBOR-3M", issue, maturity, quoted_margin=0.0, face=1_000_000.0)
    capped = hlx.products.floating_rate_note("EUR-EURIBOR-3M", issue, maturity, quoted_margin=0.0, face=1_000_000.0, cap=0.03)
    cap = hlx.products.interest_rate_cap_floor("EUR-EURIBOR-3M", issue, maturity, notional=1_000_000.0, strike=0.03, kind="cap", first_caplet_excluded=False)
    assert ("cap_vol", "EUR") in capped.market_data_needs()
    assert ("cap_vol", "EUR") not in plain.market_data_needs()
    assert capped.npv(m) == pytest.approx(plain.npv(m) - cap.npv(m), abs=1e-6)
    floored = hlx.products.floating_rate_note("EUR-EURIBOR-3M", issue, maturity, quoted_margin=0.0, face=1_000_000.0, floor=0.02)
    assert floored.npv(m) > plain.npv(m)
    with pytest.raises(hlx.PricingError, match="cap vol"):
        capped.npv(hlx.MarketContext(valuation).with_discount("EUR", curve).with_projection("EUR-EURIBOR-3M", curve))
    with pytest.raises(hlx.PricingError, match="FloatingRateNote"):
        capped.cashflow_records(m)
    with pytest.raises(hlx.PricingError, match="FloatingRateNote"):
        hlx.products.floating_rate_note("EUR-EURIBOR-3M", issue, maturity, quoted_margin=0.0, face=1_000_000.0, issuer="ACME/SeniorUnSec/XR14/USD", cap=0.03).npv(m)


def test_the_yield_is_quoted_on_the_basis_own_day_count():
    """A yield is quoted on a day count of its own. The
    bond accrues on 30/360; named on Act/360 it is another number, and naming
    nothing is naming the bond's own."""
    bond = hlx.products.fixed_rate_bond(
        "USD", D(2026, 1, 15), D(2031, 1, 15), coupon=0.05, frequency="SemiAnnual", day_count="30/360"
    )
    settle = D(2026, 1, 15)
    assert bond.accrued(settle) == 0.0
    dirty = 98.0
    # Fixed yields this test pins, one per day count, semiannually compounded.
    for day_count, reference in [
        ("30/360", 0.054625133875791806),
        ("ACT/360", 0.05384226625822054),
        ("ACT/365.FIXED", 0.054600192129465396),
    ]:
        y = bond.yield_(dirty, settle, "dirty", "ust", day_count=day_count)
        assert y == pytest.approx(reference, abs=1e-12)
        assert bond.price(y, settle, "dirty", "ust", day_count=day_count) == pytest.approx(
            dirty, abs=1e-9
        )
    # Naming the bond's own changes nothing; naming another does.
    own = bond.yield_(dirty, settle, "dirty", "ust")
    assert bond.yield_(dirty, settle, "dirty", "ust", day_count="30/360") == own
    assert abs(bond.yield_(dirty, settle, "dirty", "ust", day_count="ACT/360") - own) > 1e-4
    # And a duration reads on the named basis too.
    assert bond.modified_duration(own, settle, "ust", day_count="ACT/360") != pytest.approx(
        bond.modified_duration(own, settle, "ust"), abs=1e-12
    )


def test_the_bond_pays_on_its_payment_calendar():
    """A payment calendar rolls the cash onto a business day
    while the accrual stays on the unadjusted boundaries — the street's bond,
    an unadjusted schedule with a rolled payment."""
    plain = hlx.products.fixed_rate_bond(
        "USD", D(2026, 1, 11), D(2031, 1, 11), coupon=0.05, frequency="SemiAnnual", day_count="30/360"
    )
    rolled = plain.with_payment_calendar(hlx.Calendar("USNY"))
    # The maturity is a Saturday; the rolled bond pays on the Monday.
    assert plain.payment_date(D(2031, 1, 11)) == D(2031, 1, 11)
    assert rolled.payment_date(D(2031, 1, 11)) == D(2031, 1, 13)
    settle = D(2026, 7, 13)
    # Same accrued, same coupon amounts, later cash — so a lower dirty price.
    assert rolled.accrued(settle) == plain.accrued(settle)
    assert rolled.price(0.045, settle, "dirty", "ust") < plain.price(
        0.045, settle, "dirty", "ust"
    )
    # The convention that adjusts nothing leaves the bond alone.
    inert = plain.with_payment_calendar(hlx.Calendar("USNY"), "none")
    assert inert.price(0.045, settle, "dirty", "ust") == plain.price(
        0.045, settle, "dirty", "ust"
    )


def test_a_restated_swaps_begun_funding_period_prices_or_refuses_by_name():
    t = datetime.date(2026, 10, 1)
    bond = hlx.products.fixed_rate_bond(
        "USD", datetime.date(2025, 1, 15), datetime.date(2031, 1, 15),
        coupon=0.04, frequency="6M", day_count="30/360", face=100.0,
    )
    flat = lambda r: hlx.curves.DiscountCurve.flat(t, r)  # noqa: E731
    m = hlx.MarketContext(t).with_discount("USD", flat(0.04)).with_repo_curve("GC", flat(0.039))
    schedule = [datetime.date(2026, 9, 1), datetime.date(2027, 3, 1), datetime.date(2027, 9, 1)]

    def trs(**funding):
        return hlx.products.bond_total_return_swap(
            bond, notional=1e7, initial_price=99.0, reset_schedule=schedule, repo_key="GC",
            funding_margin=0.005, **funding,
        )

    fixed = trs(funding_gearing=0.0).npv(m)
    sofr = trs(funding_index="USD-SOFR").npv(
        m.with_projection("USD-SOFR", flat(0.04)).with_fixings([("USD-SOFR", schedule[0], 0.043)])
    )
    assert math.isfinite(fixed) and math.isfinite(sofr) and fixed != sofr
    with pytest.raises(hlx.PricingError, match="names no funding index"):
        trs().npv(m)


def test_the_bond_accrues_on_rolled_boundaries_when_asked():
    """An accrual adjustment rolls the boundaries themselves: a Saturday coupon
    date accrues to the Monday."""
    plain = hlx.products.fixed_rate_bond(
        "USD", D(2026, 1, 4), D(2028, 1, 4), coupon=0.03, frequency="SemiAnnual", day_count="ACT/360"
    )
    adjusted = plain.with_accrual_adjustment(hlx.Calendar("WEEKDAYS"))
    monday = D(2026, 7, 6)
    # Unadjusted, the period ended on the Saturday and two days have accrued.
    assert plain.accrued(monday) == pytest.approx(3.0 * 2 / 360, abs=1e-12)
    # Rolled, the period ends on the Monday: nothing has accrued yet.
    assert adjusted.accrued(monday) == 0.0
    assert adjusted.payment_date(monday) == monday


def test_the_bond_settles_on_its_lag():
    """`settlement_date` reads the lag off the bond; `bonds.z_spread` settles there."""
    plain = hlx.products.fixed_rate_bond(
        "USD", D(2025, 1, 15), D(2031, 1, 15), coupon=0.05, frequency="SemiAnnual", day_count="30/360"
    )
    lagged = plain.with_settlement_lag(3, hlx.Calendar("WEEKDAYS"))
    thursday = D(2026, 1, 15)
    assert plain.settlement_date(thursday) == thursday
    assert lagged.settlement_date(thursday) == D(2026, 1, 20)
    market = hlx.MarketContext(thursday).with_discount("USD", hlx.curves.DiscountCurve.flat(thursday, 0.04))
    assert hlx.bonds.z_spread(lagged, market, 101.0, "dirty") != hlx.bonds.z_spread(plain, market, 101.0, "dirty")


def test_a_bond_total_return_swap_tables_its_two_legs():
    """The `Return` and `Funding` flows: their `pv` sums to the swap's value,
    and the other side flips every row."""
    bond = hlx.products.fixed_rate_bond(
        "EUR", D(2026, 1, 9), D(2031, 1, 9), coupon=0.03, frequency="Annual", day_count="30/360")
    valuation = D(2026, 1, 9)
    dates = [valuation + datetime.timedelta(days=730), valuation + datetime.timedelta(days=4380)]
    market = (hlx.MarketContext(valuation)
              .with_discount("EUR", flat_curve(valuation, 0.02, dates))
              .with_repo_curve("SEC", flat_curve(valuation, 0.015, dates)))

    def swap(paying):
        return hlx.products.bond_total_return_swap(
            bond, notional=1_000_000.0, initial_price=100.0,
            reset_schedule=[D(2026, 1, 9), D(2026, 7, 9), D(2027, 1, 11)], repo_key="SEC",
            side="payer" if paying else "receiver", funding_notional=1_000_000.0, funding_rate=0.01)

    payer = swap(True)
    rows = payer.cashflow_records(market).to_dict()
    assert rows["kind"] == ["Return", "Return", "Funding", "Funding"]
    assert math.isclose(sum(rows["pv"]), payer.npv(market), rel_tol=1e-13)
    receiver = swap(False).cashflow_records(market).to_dict()
    assert receiver["pv"] == [-pv for pv in rows["pv"]]


def test_the_floating_rate_note_accrues_on_its_own_terms():
    """A note stating its day count, calendar and convention is the leg of
    coupons on that schedule; stating the index's own is the plain note."""
    target = hlx.Calendar("TARGET")
    issue, maturity = D(2019, 2, 8), D(2024, 2, 8)
    own = hlx.products.floating_rate_note(
        "EUR-EURIBOR-6M", issue, maturity, quoted_margin=0.0, face=100.0,
        day_count="30/360", accrual_calendar=target, business_day_convention="following",
        projection="accrual_period",
    )
    bounds = hlx.dates.schedule(issue, maturity, "6M", target, "Following", stub="ShortInitial").dates()
    coupons = [
        hlx.legs.ibor_coupon("EUR", a, b, b, notional=100.0, index="EUR-EURIBOR-6M", day_count="30/360",
                             fixing_date=target.add_business_days(a, -2), fixing_window="value_dates")
        for a, b in zip(bounds, bounds[1:])
    ]
    leg = hlx.Leg(coupons + [hlx.legs.redemption("EUR", bounds[-1], amount=100.0)], "receive", "EUR")
    valuation = D(2021, 5, 3)
    curve = flat_curve(valuation, 0.01, [D(2025, 1, 1)])
    m = (hlx.MarketContext(valuation).with_discount("EUR", curve).with_projection("EUR-EURIBOR-6M", curve)
         .with_fixings([("EUR-EURIBOR-6M", D(2021, 2, 4), 0.005)]))
    assert own.npv(m) == pytest.approx(leg.npv(m), rel=1e-12)
    rows = own.cashflow_records(m).to_dict()
    # The table holds the live rows: the last six coupons on the rolled grid.
    assert [r for r, k in zip(rows["accrual_end"], rows["kind"]) if k == "Ibor"] == bounds[-6:]
    # 8 Aug 2021 is a Sunday: 30/360 over 8 Feb to 9 Aug, not Act/360.
    assert rows["year_fraction"][0] == pytest.approx(181 / 360)
    plain = hlx.products.floating_rate_note("EUR-EURIBOR-6M", issue, maturity, quoted_margin=0.0, face=100.0)
    same = hlx.products.floating_rate_note(
        "EUR-EURIBOR-6M", issue, maturity, quoted_margin=0.0, face=100.0,
        day_count="ACT/360", accrual_calendar=target, business_day_convention="ModFollowing",
    )
    assert same.npv(m) == plain.npv(m) != own.npv(m)
    with pytest.raises(ValueError):
        hlx.products.floating_rate_note("EUR-EURIBOR-6M", issue, maturity, quoted_margin=0.0, face=100.0, projection="sideways")


def test_a_rate_vol_surface_is_read_on_its_own_day_count():
    """A flat 25% on Act/360 is the same variance to every fixing as
    25% · sqrt(365/360) on Act/365F, so a capped note prices the same on
    either — an Act/360 optionlet vol without restating it."""
    surface = hlx.vols.RateVolSurface([1.0], [0.5], [[0.25]], "lognormal", day_count="ACT/360")
    assert surface.day_count().code() == "ACT/360"
    assert hlx.vols.RateVolSurface([1.0], [0.5], [[0.25]], "lognormal").day_count().code() == "ACT/365.FIXED"
    restated = hlx.vols.RateVolSurface([1.0], [0.5], [[0.25 * math.sqrt(365.0 / 360.0)]], "lognormal")
    valuation = D(2026, 1, 5)
    curve = flat_curve(valuation, 0.03, [D(2033, 1, 1)])
    market = hlx.MarketContext(valuation).with_discount("EUR", curve).with_projection("EUR-EURIBOR-6M", curve)
    note = hlx.products.floating_rate_note("EUR-EURIBOR-6M", D(2026, 1, 15), D(2031, 1, 15), quoted_margin=0.0, face=1e6, cap=0.035)
    on_360, on_365 = note.npv(market.with_cap_vols("EUR", surface)), note.npv(market.with_cap_vols("EUR", restated))
    assert on_360 == pytest.approx(on_365, rel=1e-12)
    plain = hlx.products.floating_rate_note("EUR-EURIBOR-6M", D(2026, 1, 15), D(2031, 1, 15), quoted_margin=0.0, face=1e6)
    assert on_360 < plain.npv(market)


@pytest.mark.parametrize("amortising", [False, True])
def test_bond_forward_coupon_discounting(amortising):
    import pickle

    today, coupon, end = D(2026, 3, 15), D(2026, 7, 15), D(2026, 9, 15)
    bond = hlx.products.fixed_rate_bond(
        "USD", D(2026, 1, 15), D(2030, 1, 15), coupon=0.045, frequency="Semiannual", day_count="ACT/365.FIXED"
    )
    if amortising:
        # The first coupon date also returns 25 of principal. Only coupon
        # income should change discount curves when switching modes.
        bond = bond.with_amortisation([1.0] + [0.75] * 7)
    flat = hlx.curves.DiscountCurve.flat
    market = hlx.MarketContext(today).with_discount("USD", flat(today, 0.04)).with_repo_curve("GC", flat(today, 0.03))

    def price(**kwargs):
        return hlx.bonds.forward_price(bond, market, end, "clean", repo_key="GC", **kwargs)

    def trade(mode):
        return hlx.products.bond_forward(
            bond, notional=1e6, strike=price(), forward_date=end, settlement_date=end,
            repo_key="GC", coupon_discounting=mode,
        )

    def df(rate, day):
        return math.exp(-rate * (day - today).days / 365)

    income = 4.5 * (coupon - D(2026, 1, 15)).days / 365
    delta = income * (df(0.03, coupon) - df(0.04, coupon)) / df(0.03, end)
    for mode in hlx.bonds.CouponDiscounting.members():
        assert price(coupon_discounting=mode) == price(coupon_discounting=mode.code())
        assert trade(mode).npv(market) == trade(mode.code()).npv(market)
    assert price() == price(coupon_discounting="repo")
    assert abs(price(coupon_discounting="csa") - price() - delta) < 1e-11
    assert abs(trade("repo").npv(market)) < 1e-6
    csa = pickle.loads(pickle.dumps(trade("csa")))
    expected = delta * 10000 * df(0.04, end)
    assert abs(csa.npv(market) - expected) < 1e-6
    assert abs(csa.cashflow_records(market).to_dict()["pv"][0] - expected) < 1e-6
    with pytest.raises(ValueError, match="coupon_discounting"):
        trade("unknown")
    with pytest.raises(ValueError, match="coupon_discounting"):
        price(coupon_discounting="unknown")
