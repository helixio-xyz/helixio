"""The Hull-White workflow through the package: the strip a callable implies,
the fit to quoted swaption vols, the fit's quote sensitivities against a
bumped re-calibration, calibrate-and-pin feeding a valuation, and market vega
against bump-recalibrate-reprice.

The synthetic round trip — quotes that are the model's own prices, so a fit
must recover σ — lives in the binding crate's parity test, which can reach
the swaption kernel; what a Python caller can check is the workflow, and it
is checked here numerically rather than structurally.

The Hull-White fit runs through the package.
"""

import datetime

import pytest

import helixio as hlx

from support import flat_curve, on

D = datetime.date
VALUATION = D(2026, 1, 1)
DATES = [D(2028, 1, 1), D(2033, 1, 1)]
A = 0.03
CALLS = [{"date": D(2028, 6, 15), "price": 100.0, "kind": "call"}, {"date": D(2029, 6, 15), "price": 100.0, "kind": "call"}]
CALL_DATES = [row["date"] for row in CALLS]
QUOTES = [0.0060, 0.0065]


@pytest.fixture(scope="module")
def callable_bond() -> hlx.Instrument:
    bond = hlx.products.fixed_rate_bond("USD", VALUATION, D(2031, 1, 1), coupon=0.06, frequency="Annual", day_count="30/360")
    return hlx.products.callable_bond(bond, CALLS)


def market(quotes=QUOTES) -> hlx.MarketContext:
    m = hlx.MarketContext(VALUATION).with_discount("USD", flat_curve(VALUATION, 0.045, DATES))
    for expiry, vol in zip(CALL_DATES, quotes):
        m = m.with_flat_swaption_vol("USD", expiry, D(2031, 1, 1), vol)
    return m


def test_the_strip_is_one_swaption_per_call(callable_bond):
    strip = hlx.models.strip_from_callable(callable_bond, VALUATION)
    assert strip == [(D(2028, 6, 15), D(2031, 1, 1)), (D(2029, 6, 15), D(2031, 1, 1))]
    bullet = hlx.products.callable_bond(
        hlx.products.fixed_rate_bond("USD", VALUATION, D(2031, 1, 1), coupon=0.06, frequency="Annual", day_count="30/360"), []
    )
    assert hlx.models.strip_from_callable(bullet, VALUATION) == []
    with pytest.raises(ValueError, match="CreditDefaultSwap"):
        from support import NOTIONAL, TRADE

        hlx.models.strip_from_callable(
            hlx.products.credit_default_swap(TRADE, "ACME", "USD", "5Y", notional=NOTIONAL, coupon=0.01), VALUATION
        )


def test_the_fit_reports_what_it_fitted(callable_bond):
    fit = hlx.calibration.hull_white(market(), callable_bond, A)
    assert fit.currency() == "USD"
    assert fit.mean_reversion() == A
    assert 0.0 < fit.sigma() < 0.5
    # Gauss-Newton: a handful of evaluations, where a golden section took ~40.
    assert fit.evaluations() < 20
    rows = fit.fits()
    strip = hlx.models.strip_from_callable(callable_bond, VALUATION)
    assert rows.columns == ["expiry", "end", "market", "model", "vol_misfit"]
    assert list(zip(rows["expiry"], rows["end"])) == strip
    # One σ cannot fit two quotes exactly; the misfits straddle zero.
    misfits = rows["vol_misfit"]
    assert min(misfits) <= 0.0 <= max(misfits)
    assert all(abs(misfit) < 1e-3 for misfit in misfits)
    sens = fit.quote_sensitivities()
    assert list(zip(sens["expiry"], sens["end"])) == strip
    assert all(d > 0.0 for d in sens["d_sigma_d_vol"]), (
        "a higher quoted vol fits a higher sigma"
    )


def test_an_explicit_strip_is_the_callable_path_on_its_strip(callable_bond):
    """`hull_white_strip` takes the `(expiry, end)` pairs directly: on the
    strip the callable implies it is the callable fit exactly, and a chosen
    sub-strip fits on just the quotes it names — no bond needed to imply
    them."""
    strip = hlx.models.strip_from_callable(callable_bond, VALUATION)
    via_bond = hlx.calibration.hull_white(market(), callable_bond, A)
    via_strip = hlx.calibration.hull_white_strip(market(), "USD", strip, A)
    assert via_strip.sigma() == via_bond.sigma()
    assert via_strip.mean_reversion() == A
    sub = hlx.calibration.hull_white_strip(market(), "USD", strip[:1], A)
    assert len(sub.fits()["expiry"]) == 1
    with pytest.raises(hlx.CalibrationError):
        hlx.calibration.hull_white_strip(market(), "USD", [], A)


def test_the_quote_sensitivities_predict_a_recalibration(callable_bond):
    fit = hlx.calibration.hull_white(market(), callable_bond, A)
    h = 1e-6
    for i, reported in enumerate(fit.quote_sensitivities()["d_sigma_d_vol"]):
        up = list(QUOTES)
        up[i] += h
        down = list(QUOTES)
        down[i] -= h
        difference = (
            hlx.calibration.hull_white(market(up), callable_bond, A).sigma()
            - hlx.calibration.hull_white(market(down), callable_bond, A).sigma()
        ) / (2 * h)
        assert abs(reported - difference) <= 1e-4 * max(abs(difference), 1e-3), i


def test_calibrate_and_pin_feeds_the_valuation(callable_bond):
    pinned, fit = hlx.calibration.hull_white_pinned(market(), callable_bond, A)
    assert pinned.pinned_input("HW-USD-SIGMA") == fit.sigma()
    assert pinned.pinned_input("HW-USD-MEAN-REVERSION") == A
    assert pinned.try_pinned_input("HW-USD-NOTHING") is None
    # The pinned market is the hand-pinned one, and the quotes survive it.
    by_hand = market().with_hull_white("USD", A, fit.sigma())
    assert callable_bond.npv(pinned) == callable_bond.npv(by_hand)
    assert pinned.pinned_input("SWAPTION-NVOL-USD-2028-06-15x2031-01-01") == QUOTES[0], (
        "the quote pin spells the core's label"
    )
    # An unpinned market cannot price the callable at all.
    with pytest.raises(hlx.PricingError):
        callable_bond.npv(market())


def test_market_vega_matches_bump_recalibrate_reprice(callable_bond):
    pinned, fit = hlx.calibration.hull_white_pinned(market(), callable_bond, A)
    book = hlx.Book().add("CALL-001", callable_bond, 1.0)
    vega = on(book, pinned).market_vega(fit)
    assert vega.columns == ["expiry", "end", "vega"]
    assert list(zip(vega["expiry"], vega["end"])) == hlx.models.strip_from_callable(
        callable_bond, VALUATION
    )
    h = 1e-6
    for i, reported in enumerate(vega["vega"]):
        bumped = list(QUOTES)
        bumped[i] += h
        up_market, _ = hlx.calibration.hull_white_pinned(market(bumped), callable_bond, A)
        bumped[i] -= 2 * h
        down_market, _ = hlx.calibration.hull_white_pinned(market(bumped), callable_bond, A)
        difference = (callable_bond.npv(up_market) - callable_bond.npv(down_market)) / (2 * h)
        assert abs(reported - difference) <= 1e-3 * max(abs(difference), 1e-6), i
    # A book of nothing has no vega; the rows are the strip's, still.
    assert all(v == 0.0 for v in on(hlx.Book(), pinned).market_vega(fit)["vega"])


def test_the_refusals_name_what_is_missing(callable_bond):
    only_first = hlx.MarketContext(VALUATION).with_discount("USD", flat_curve(VALUATION, 0.045, DATES))
    only_first = only_first.with_flat_swaption_vol("USD", CALLS[0]["date"], D(2031, 1, 1), 0.0060)
    with pytest.raises(hlx.CalibrationError, match="2029-06-15x2031-01-01"):
        hlx.calibration.hull_white(only_first, callable_bond, A)
    bullet = hlx.products.callable_bond(
        hlx.products.fixed_rate_bond("USD", VALUATION, D(2031, 1, 1), coupon=0.06, frequency="Annual", day_count="30/360"), []
    )
    with pytest.raises(hlx.CalibrationError, match="strip"):
        hlx.calibration.hull_white(market(), bullet, A)
    with pytest.raises(ValueError, match="currency"):
        hlx.MarketContext(VALUATION).with_flat_swaption_vol("DOLLARS", CALLS[0]["date"], D(2031, 1, 1), 0.006)


# --- the piecewise shape ------------------------------------------------------------

PHI_0 = 0.3989422804014327


def _years(date: datetime.date) -> float:
    return (date - VALUATION).days / 365.0


def _underlying(expiry: datetime.date, end: datetime.date):
    """The calibration's own annual Act/365F underlying, rebuilt."""
    expiry_years, tenor = _years(expiry), (end - expiry).days / 365.0
    n = max(round(tenor), 1)
    dates, taus, prev = [], [], expiry
    for i in range(1, n + 1):
        date = end if i == n else VALUATION + datetime.timedelta(days=round((expiry_years + tenor * i / n) * 365.0))
        taus.append((date - prev).days / 365.0)
        dates.append(date)
        prev = date
    return dates, taus, expiry_years


def term_market(values) -> hlx.MarketContext:
    """Quotes that are the term model's own ATM prices, as normal vols."""
    curve = flat_curve(VALUATION, 0.045, DATES)
    model = hlx.models.HullWhite(A, [(_years(expiry), v) for expiry, v in zip(CALL_DATES, values)])
    m = hlx.MarketContext(VALUATION).with_discount("USD", curve)
    for expiry in CALL_DATES:
        dates, taus, life = _underlying(expiry, D(2031, 1, 1))
        annuity = sum(t * curve.discount(d) for d, t in zip(dates, taus))
        forward = (curve.discount(expiry) - curve.discount(dates[-1])) / annuity
        coupons = [forward * t for t in taus]
        coupons[-1] += 1.0
        price = hlx.models.coupon_bond_option(model, curve, expiry, dates, coupons, 1.0, "put")
        m = m.with_flat_swaption_vol("USD", expiry, D(2031, 1, 1), price / (annuity * life**0.5 * PHI_0))
    return m


def test_a_piecewise_fit_round_trips_its_own_term(callable_bond):
    truth = [0.010, 0.014]
    fit = hlx.calibration.hull_white(term_market(truth), callable_bond, A, shape="piecewise")
    assert fit.shape().code() == "piecewise"
    sigma = fit.sigma()
    assert sigma.columns == ["end", "sigma"]
    assert list(sigma["end"]) == CALL_DATES
    for got, want in zip(sigma["sigma"], truth):
        assert abs(got - want) < 1e-8
    assert all(abs(m) < 1e-9 for m in fit.fits()["vol_misfit"])
    sens = fit.quote_sensitivities()
    assert sens.columns == ["piece", "expiry", "end", "d_sigma_d_vol"]
    # The first piece does not move with the second quote.
    rows = list(zip(sens["piece"], sens["expiry"], sens["d_sigma_d_vol"]))
    assert [d for piece, expiry, d in rows if piece == CALLS[0]["date"] and expiry == CALLS[1]["date"]] == [0.0]


def test_a_piecewise_pin_writes_dated_labels(callable_bond):
    pinned, fit = hlx.calibration.hull_white_pinned(term_market([0.010, 0.014]), callable_bond, A, shape="piecewise")
    assert pinned.try_pinned_input("HW-USD-SIGMA") is None
    pieces = list(zip(fit.sigma()["end"], fit.sigma()["sigma"]))
    for end, value in pieces:
        assert pinned.pinned_input(f"HW-USD-SIGMA-{end.isoformat()}") == value
    by_hand = term_market([0.010, 0.014]).with_hull_white("USD", A, pieces)
    assert callable_bond.npv(pinned) == callable_bond.npv(by_hand)


def test_an_unknown_shape_is_refused(callable_bond):
    with pytest.raises(ValueError, match="piecewise"):
        hlx.calibration.hull_white(market(), callable_bond, A, shape="smooth")
    assert hlx.calibration.hull_white(market(), callable_bond, A, shape=hlx.calibration.SigmaShape.Flat).shape().code() == "flat"


def test_an_infeasible_term_names_its_point(callable_bond):
    m = term_market([0.014, 0.014]).with_flat_swaption_vol("USD", CALLS[1]["date"], D(2031, 1, 1), 0.0005)
    with pytest.raises(hlx.CalibrationError, match="2029-06-15x2031-01-01"):
        hlx.calibration.hull_white(m, callable_bond, A, shape="piecewise")


# --- reading the swaption surface where no flat vol is pinned ----------------------

END = D(2031, 1, 1)


def surface_market(vol, convention="normal") -> hlx.MarketContext:
    grid = [[vol, vol], [vol, vol], [vol, vol]]
    return (
        hlx.MarketContext(VALUATION)
        .with_discount("USD", flat_curve(VALUATION, 0.045, DATES))
        .with_swaption_vols("USD", hlx.vols.RateVolSurface([0.25, 1.0, 10.0], [1.0, 30.0], grid, convention))
    )


def test_a_strip_reads_the_surface_where_nothing_is_pinned():
    strip = [(CALLS[0]["date"], END)]
    fit = hlx.calibration.hull_white_strip(surface_market(0.0062), "USD", strip, A)
    assert fit.surface_points() == strip
    assert abs(fit.fits()["vol_misfit"][0]) < 1e-10
    # The same fit as the vol pinned flat under the point's label.
    pinned = hlx.calibration.hull_white_strip(market([0.0062]), "USD", strip, A)
    assert fit.sigma() == pytest.approx(pinned.sigma(), rel=1e-12)
    assert len(fit.quote_sensitivities()) == 0 and len(pinned.quote_sensitivities()) == 1


def test_a_pinned_vol_wins_over_the_surface():
    strip = [(CALLS[0]["date"], END)]
    both = surface_market(0.0090).with_flat_swaption_vol("USD", CALLS[0]["date"], END, 0.0060)
    fit = hlx.calibration.hull_white_strip(both, "USD", strip, A)
    assert fit.surface_points() == []
    pinned = hlx.calibration.hull_white_strip(market([0.0060]), "USD", strip, A)
    assert fit.sigma() == pytest.approx(pinned.sigma(), rel=1e-12)


def test_a_mixed_strip_reports_only_its_pinned_quotes():
    strip = [(CALLS[0]["date"], END), (CALLS[1]["date"], END), (D(2030, 6, 15), END)]
    m = surface_market(0.0063).with_flat_swaption_vol("USD", CALLS[0]["date"], END, 0.0060)
    fit = hlx.calibration.hull_white_strip(m, "USD", strip, A)
    assert fit.surface_points() == strip[1:]
    sens = fit.quote_sensitivities()
    assert len(sens) == 1 and list(sens["expiry"]) == [CALLS[0]["date"]]


def test_a_lognormal_surface_is_read_at_its_normal_equivalent():
    strip = [(CALLS[0]["date"], END)]
    fit = hlx.calibration.hull_white_strip(surface_market(0.20, "lognormal"), "USD", strip, A)
    assert fit.surface_points() == strip
    assert abs(fit.fits()["vol_misfit"][0]) < 1e-10
    # At the money a 20% Black vol is about 20% of the ~4.6% forward in normal vol.
    near = hlx.calibration.hull_white_strip(surface_market(0.20 * 0.046), "USD", strip, A)
    assert fit.sigma() == pytest.approx(near.sigma(), rel=0.01)


def test_joint_speed_and_sigma_propagate_to_callable_vega(callable_bond):
    def date(years):
        return VALUATION + datetime.timedelta(days=365 * years)

    strip = [(date(1), date(3)), (date(4), date(9))]
    curve = flat_curve(VALUATION, 0.035, [date(1), date(10)])
    base = hlx.MarketContext(VALUATION).with_discount("USD", curve)
    quotes = [0.010350171491423877, 0.008624959727113884]

    def calibrate(q):
        m = base
        for (expiry, end), vol in zip(strip, q):
            m = m.with_flat_swaption_vol("USD", expiry, end, vol)
        fit = hlx.calibration.hull_white_joint(m, "USD", strip)
        return fit, m.with_hull_white("USD", fit.mean_reversion(), fit.sigma())

    fit, pinned = calibrate(quotes)
    assert fit.mean_reversion() == pytest.approx(0.065, abs=1e-11)
    assert fit.sigma() == pytest.approx(0.011, abs=1e-12)
    rows = fit.quote_sensitivities()
    assert rows.columns == ["expiry", "end", "d_sigma_d_vol", "d_mean_reversion_d_vol"]
    book = hlx.Book().add("joint", callable_bond, 1.0)
    vega = on(book, pinned).market_vega(fit)["vega"]
    assert len(vega) == 2
    for i, reported in enumerate(vega):
        h = 1e-7
        q = quotes.copy()
        q[i] += h
        up, hi = calibrate(q)
        q[i] -= 2*h
        down, lo = calibrate(q)
        assert rows["d_sigma_d_vol"][i] == pytest.approx((up.sigma()-down.sigma())/(2*h), abs=1e-7)
        speed = (up.mean_reversion()-down.mean_reversion())/(2*h)
        assert rows["d_mean_reversion_d_vol"][i] == pytest.approx(speed, abs=1e-6)
        diff = (callable_bond.npv(hi)-callable_bond.npv(lo))/(2*h)
        assert reported == pytest.approx(diff, rel=1e-4, abs=1e-6)
    with pytest.raises(hlx.CalibrationError):
        hlx.calibration.hull_white_joint(base, "USD", strip[:1])
