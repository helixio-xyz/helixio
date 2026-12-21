"""The cap and floor through the package: a strip of options on a term
index's own coupons, priced off the currency's cap vol surface.
Cap − floor is the swap identity; the cap vol pin and the constructor; the
needs list `cap_vol`.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import risk_pair

D = datetime.date
VALUATION = D(2026, 1, 1)
EFFECTIVE, TERMINATION = D(2026, 1, 15), D(2028, 1, 15)
INDEX = "EUR-EURIBOR-3M"
NOTIONAL = 10_000_000.0
STRIKE = 0.025


def curve() -> hlx.curves.DiscountCurve:
    zeros = [(D(2026, 7, 1), 0.020), (D(2027, 1, 1), 0.023), (D(2028, 1, 1), 0.027), (D(2031, 1, 1), 0.030)]
    return hlx.curves.DiscountCurve(
        VALUATION, [(date, math.exp(-z * (date - VALUATION).days / 365.0)) for date, z in zeros]
    )


def surface(level: float, vol_convention: str = "normal") -> hlx.vols.RateVolSurface:
    return hlx.vols.RateVolSurface([0.5, 1.0, 2.0], [0.25, 0.5], [[level, level * 1.1], [level * 1.2, level * 1.3], [level * 1.4, level * 1.5]], vol_convention=vol_convention)


def market(vols: hlx.vols.RateVolSurface | None) -> hlx.MarketContext:
    m = hlx.MarketContext(VALUATION).with_discount("EUR", curve()).with_projection(INDEX, curve())
    return m if vols is None else m.with_cap_vols("EUR", vols)


def test_the_cap_declares_its_needs_and_is_the_index_strip():
    cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=False)
    assert cap.product().code() == "InterestRateCapFloor"
    needs = dict(cap.market_data_needs())
    assert needs["cap_vol"] == "EUR" and needs["projection"] == INDEX and needs["discount"] == "EUR"
    assert cap.legs() is None
    # An overnight index is a cap underlying too, but only with a frequency.
    with pytest.raises(ValueError, match="needs a coupon frequency"):
        hlx.products.interest_rate_cap_floor("EUR-ESTR", EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=False)
    with pytest.raises(ValueError, match="not a registered index"):
        hlx.products.interest_rate_cap_floor("EUR-NOSUCH", EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=False)
    with pytest.raises(ValueError, match="cap-floor kind"):
        hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, kind="collar", first_caplet_excluded=False)
    with pytest.raises(ValueError):
        hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, EFFECTIVE, notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=False)


@pytest.mark.parametrize("convention, level", [("normal", 0.008), ("lognormal", 0.30)])
def test_cap_minus_floor_is_the_swap(convention, level):
    m = market(surface(level, convention))
    cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, kind="cap", first_caplet_excluded=False)
    floor = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, kind="floor", first_caplet_excluded=False)
    assert cap.npv(m) > 0.0 and floor.npv(m) > 0.0
    # The identity from the projection curve itself: Σ N·τ·DF·(F − K) with the
    # index's own coupons, read through a swap paying fixed at the strike.
    atm = cap.par_rate(m)
    assert abs(hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=atm, kind="cap", first_caplet_excluded=False).npv(m)
               - hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=atm, kind="floor", first_caplet_excluded=False).npv(m)) < 1e-6
    # Struck above the ATM, the cap is cheaper than the floor and vice versa.
    assert hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=atm + 0.01, kind="cap", first_caplet_excluded=False).npv(m) < \
        hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=atm + 0.01, kind="floor", first_caplet_excluded=False).npv(m)
    # More vol, more value, for both.
    richer = market(surface(level * 2, convention))
    assert cap.npv(richer) > cap.npv(m) and floor.npv(richer) > floor.npv(m)


def test_the_book_risks_the_cap_on_the_cap_surface():
    m = market(surface(0.008)).with_swaption_vols("EUR", surface(0.008))
    cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=False)
    book = hlx.Book().add("CAP", cap, 1.0)
    value, rows = risk_pair(book, m)
    assert abs(value - cap.npv(m)) < 1e-9
    keys = [k for k, _ in rows.to_rows()]
    assert any("cap vol" in k for k in keys), keys
    assert not any(k.startswith("rate vol") for k in keys), keys
    assert ("cap_vol", "EUR") in m.contents()
    with pytest.raises(hlx.PricingError, match="cap vol"):
        cap.npv(market(None))


def test_stripped_caplet_vols_reprice_the_term_caps():
    """Caplet vols stripped from term cap quotes reprice every
    quoted cap at its own at-the-money strike under the pinned surface."""
    m = market(None)
    quotes = [(D(2027, 1, 15), 0.0070), (D(2028, 1, 15), 0.0085), (D(2029, 1, 15), 0.0095)]
    surface = hlx.vols.caplet_vols(INDEX, EFFECTIVE, quotes, market=m)
    assert surface.vol_convention().code() == "normal" and surface.tenors() == [0.25]
    assert len(surface.expiries()) == 11  # the first caplet is not the market's
    pinned = m.with_cap_vols("EUR", surface)
    for termination, vol in quotes:
        flat = m.with_cap_vols("EUR", hlx.vols.RateVolSurface([1.0], [0.25], [[vol]]))
        probe = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, termination, notional=NOTIONAL, strike=0.0, first_caplet_excluded=True)
        atm = probe.par_rate(flat)
        cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, termination, notional=NOTIONAL, strike=atm, first_caplet_excluded=True)
        quoted = cap.npv(flat)
        assert cap.npv(pinned) == pytest.approx(quoted, rel=1e-9)
    with pytest.raises(hlx.PricingError):
        hlx.vols.caplet_vols(INDEX, EFFECTIVE, [(D(2027, 1, 15), 0.008), (D(2029, 1, 15), 0.001)], market=m, strike=STRIKE)
    # An overnight ladder strips too, but only with a coupon frequency.
    with pytest.raises(ValueError, match="needs a coupon frequency"):
        hlx.vols.caplet_vols("EUR-ESTR", EFFECTIVE, quotes, market=m)


def test_the_per_caplet_scheme_strips_like_the_reference_and_reprices():
    """The caplet-by-caplet strip reprices
    every quoted cap too, differs from the constant scheme between quotes,
    and needs a common strike."""
    m = market(None)
    quotes = [(D(2027, 1, 15), 0.0070), (D(2028, 1, 15), 0.0085), (D(2029, 1, 15), 0.0095)]
    constant = hlx.vols.caplet_vols(INDEX, EFFECTIVE, quotes, market=m, strike=STRIKE)
    per_caplet = hlx.vols.caplet_vols(INDEX, EFFECTIVE, quotes, market=m, strike=STRIKE, scheme="per_caplet")
    assert per_caplet.expiries() == constant.expiries()
    # Between quotes the two schemes disagree.
    assert max(abs(per_caplet.vol(e, 0.25) - constant.vol(e, 0.25)) for e in constant.expiries()) > 1e-4
    for surface in (constant, per_caplet):
        pinned = m.with_cap_vols("EUR", surface)
        for termination, vol in quotes:
            flat = m.with_cap_vols("EUR", hlx.vols.RateVolSurface([1.0], [0.25], [[vol]]))
            cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, termination, notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=True)
            assert cap.npv(pinned) == pytest.approx(cap.npv(flat), rel=1e-8)
    with pytest.raises(hlx.PricingError, match="strike"):
        hlx.vols.caplet_vols(INDEX, EFFECTIVE, quotes, market=m, scheme="per_caplet")
    with pytest.raises(ValueError, match="strip scheme"):
        hlx.vols.caplet_vols(INDEX, EFFECTIVE, quotes, market=m, strike=STRIKE, scheme="bootstrap")


def test_a_quoted_cap_matrix_strips_to_a_smiled_surface():
    """A `(termination x strike)` matrix strips column by column;
    every quoted cap reprices, a cap reads its own strike, and the surface
    refuses a reading that names none."""
    m = market(None)
    terminations = [D(2027, 1, 15), D(2028, 1, 15), D(2029, 1, 15)]
    strikes = [0.0150, 0.0250, 0.0400]
    vols = [
        [0.0078, 0.0070, 0.0081],
        [0.0093, 0.0085, 0.0097],
        [0.0104, 0.0095, 0.0108],
    ]
    surf = hlx.vols.caplet_smile(INDEX, EFFECTIVE, terminations, strikes, vols, market=m)
    assert surf.strikes() == strikes and surf.tenors() == [0.25]
    assert len(surf.expiries()) == 11
    # A smiled surface is read at a strike, and only at a strike.
    with pytest.raises(ValueError, match="smile"):
        surf.vol(1.0, 0.25)
    e = surf.expiries()[-1]
    assert surf.vol(e, 0.25, strikes[1]) < surf.vol(e, 0.25, strikes[0])
    # Flat beyond the quoted range, linear between.
    assert surf.vol(e, 0.25, 0.0) == surf.vol(e, 0.25, strikes[0])
    assert surf.vol(e, 0.25, 0.10) == surf.vol(e, 0.25, strikes[-1])
    mid = surf.vol(e, 0.25, (strikes[0] + strikes[1]) / 2)
    assert mid == pytest.approx((surf.vol(e, 0.25, strikes[0]) + surf.vol(e, 0.25, strikes[1])) / 2)
    # Every one of the nine quoted caps reprices off its own column.
    pinned = m.with_cap_vols("EUR", surf)
    for i, termination in enumerate(terminations):
        for j, strike in enumerate(strikes):
            flat = m.with_cap_vols("EUR", hlx.vols.RateVolSurface([1.0], [0.25], [[vols[i][j]]]))
            cap = hlx.products.interest_rate_cap_floor(
                INDEX, EFFECTIVE, termination, notional=NOTIONAL, strike=strike, first_caplet_excluded=True
            )
            assert cap.npv(pinned) == pytest.approx(cap.npv(flat), rel=1e-8)
    # An at-the-money surface still answers every strike alike.
    atm = hlx.vols.RateVolSurface([1.0], [0.25], [[0.008]])
    assert atm.strikes() is None
    assert atm.vol(1.0, 0.25) == atm.vol(1.0, 0.25, 0.42) == atm.vol(1.0, 0.25, -0.01)
    # A ragged matrix refuses, and so does a cap's smile in the swaption slot:
    # its strikes are absolute rates, and a swaption cube's are spreads to the
    # forward, so the two are not the same numbers under a different name.
    with pytest.raises(hlx.PricingError, match="one vol per strike"):
        hlx.vols.caplet_smile(INDEX, EFFECTIVE, terminations, strikes, [row[:2] for row in vols], market=m)
    with pytest.raises(hlx.PricingError, match="quoted at spreads to the forward"):
        hlx.products.european_swaption(
            hlx.products.vanilla_swap("EUR", EFFECTIVE, D(2029, 1, 15), fixed_rate=0.025, index=INDEX, notional=NOTIONAL, side="receiver"),
            D(2026, 7, 15),
            strike=0.025,
            side="payer",
        ).npv(m.with_swaption_vols("EUR", surf))


def test_the_smiled_surface_puts_vega_on_the_columns_it_reads():
    """A cap struck between two quoted strikes carries its
    vega on those two columns and no other."""
    m = market(None)
    terminations = [D(2027, 1, 15), D(2028, 1, 15)]
    strikes = [0.0150, 0.0250, 0.0400]
    vols = [[0.0078, 0.0070, 0.0081], [0.0093, 0.0085, 0.0097]]
    surf = hlx.vols.caplet_smile(INDEX, EFFECTIVE, terminations, strikes, vols, market=m)
    pinned = m.with_cap_vols("EUR", surf)
    cap = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, D(2028, 1, 15), notional=NOTIONAL, strike=0.02, first_caplet_excluded=False)
    _, rows = risk_pair(hlx.Book().add("CAP", cap, 1.0), pinned)
    touched = {k for k, v in rows.to_rows() if "cap vol" in k and abs(v) > 0.0}
    assert touched, "a cap has vega"
    assert all("@ 1.5%" in k or "@ 2.5%" in k for k in touched), touched


def test_a_cap_on_an_overnight_index_compounds_its_prints():
    """A cap on an overnight index needs a coupon frequency, reads
    that frequency's column, and earns a third of each accrual period on top of
    the variance a term caplet fixing at the same start would earn."""
    on_market = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", curve())
        .with_projection("EUR-ESTR", curve())
        .with_cap_vols("EUR", surface(0.008))
    )
    cap = hlx.products.interest_rate_cap_floor(
        "EUR-ESTR", EFFECTIVE, D(2028, 1, 15), notional=NOTIONAL, strike=STRIKE, frequency="3M", first_caplet_excluded=False
    )
    assert ("cap_vol", "EUR") in on_market.contents()
    on = cap.npv(on_market)
    assert on > 0.0
    # The term cap over the same dates earns less variance per caplet.
    term = hlx.products.interest_rate_cap_floor(INDEX, EFFECTIVE, D(2028, 1, 15), notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=False)
    assert on > term.npv(market(surface(0.008)))
    # The pairing of index kind and frequency is checked.
    with pytest.raises(ValueError, match="needs a coupon frequency"):
        hlx.products.interest_rate_cap_floor("EUR-ESTR", EFFECTIVE, D(2028, 1, 15), notional=NOTIONAL, strike=STRIKE, first_caplet_excluded=False)
    with pytest.raises(ValueError, match="takes no frequency"):
        hlx.products.interest_rate_cap_floor(
            INDEX, EFFECTIVE, D(2028, 1, 15), notional=NOTIONAL, strike=STRIKE, frequency="3M", first_caplet_excluded=False
        )


def test_an_overnight_cap_ladder_strips_and_reprices():
    """The one stripper takes an overnight ladder when given the
    coupon frequency, and every quoted cap reprices off the surface."""
    m = (
        hlx.MarketContext(VALUATION)
        .with_discount("EUR", curve())
        .with_projection("EUR-ESTR", curve())
    )
    quotes = [(D(2027, 1, 15), 0.0070), (D(2028, 1, 15), 0.0085)]
    surf = hlx.vols.caplet_vols("EUR-ESTR", EFFECTIVE, quotes, market=m, strike=STRIKE, frequency="3M")
    assert surf.tenors() == [0.25]
    pinned = m.with_cap_vols("EUR", surf)
    for termination, vol in quotes:
        cap = hlx.products.interest_rate_cap_floor(
            "EUR-ESTR", EFFECTIVE, termination, notional=NOTIONAL, strike=STRIKE, frequency="3M", first_caplet_excluded=False
        )
        flat = m.with_cap_vols("EUR", hlx.vols.RateVolSurface([1.0], [0.25], [[vol]]))
        assert cap.npv(pinned) == pytest.approx(cap.npv(flat), rel=1e-8)
    # The index kind and the frequency must agree, here as for the cap itself.
    with pytest.raises(ValueError, match="needs a coupon frequency"):
        hlx.vols.caplet_vols("EUR-ESTR", EFFECTIVE, quotes, market=m, strike=STRIKE)
    with pytest.raises(ValueError, match="takes no frequency"):
        hlx.vols.caplet_vols(INDEX, EFFECTIVE, quotes, market=m, strike=STRIKE, frequency="3M")


def test_a_cube_carries_two_index_tenors_each_smiled():
    """A currency whose 3M and 6M caps both carry a skew
    needs all three axes at once, which the cube constructor builds."""
    surf = hlx.vols.RateVolSurface.cube(
        [1.0, 3.0],
        [0.25, 0.5],
        [0.01, 0.02, 0.04],
        [
            [[0.0090, 0.0080, 0.0100], [0.0110, 0.0100, 0.0120]],
            [[0.0130, 0.0120, 0.0140], [0.0150, 0.0140, 0.0160]],
        ],
    )
    assert surf.tenors() == [0.25, 0.5] and surf.strikes() == [0.01, 0.02, 0.04]
    # Each node reads its own vol: the 3M and 6M smiles are different curves.
    assert surf.vol(1.0, 0.25, 0.02) == 0.0080
    assert surf.vol(1.0, 0.5, 0.02) == 0.0100
    # Between the two tenors at one strike, linear in vol.
    assert surf.vol(1.0, 0.375, 0.02) == pytest.approx(0.0090)
    # A misshapen cube refuses.
    with pytest.raises(ValueError, match="per tenor"):
        hlx.vols.RateVolSurface.cube([1.0], [0.25, 0.5], [0.01], [[[0.01]]])


@pytest.mark.parametrize("kind", ["cap", "floor"])
@pytest.mark.parametrize("convention, level", [("normal", 0.008), ("lognormal", 0.3)])
def test_native_iv_and_optionlet_greeks(kind, convention, level):
    trade = hlx.products.interest_rate_cap_floor(
        INDEX, EFFECTIVE, TERMINATION, notional=NOTIONAL, strike=STRIKE, kind=kind, first_caplet_excluded=False
    )

    def flat(vol):
        return market(hlx.vols.RateVolSurface([0.5, 2.0], [0.25, 0.5], [[vol, vol]] * 2, vol_convention=convention))

    m = flat(level)
    rows = trade.optionlet_greeks(m)
    assert len(rows) == 8
    assert sum(r["price"] for r in rows) == pytest.approx(trade.npv(m))
    assert all(r["gamma"] > 0 and (r["delta"] > 0) == (kind == "cap") for r in rows)
    assert all(D.fromisoformat(r["fixing"]) > VALUATION for r in rows)
    h = 1e-6
    vega = (trade.npv(flat(level+h)) - trade.npv(flat(level-h))) / (2*h)
    assert sum(r["vega"] for r in rows) == pytest.approx(vega, rel=1e-7)
    assert trade.implied_vol(m) == pytest.approx(level, abs=1e-9)
    assert trade.implied_vol(m, trade.npv(flat(level*1.2))) == pytest.approx(level*1.2, abs=1e-9)
    skew = market(surface(level, convention))
    assert trade.npv(flat(trade.implied_vol(skew))) == pytest.approx(trade.npv(skew), rel=1e-8)
