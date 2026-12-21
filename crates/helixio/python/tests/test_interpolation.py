"""The interpolation schemes through the package.

A discount curve is constructible under a named
interpolation scheme, and every scheme — the monotone splines, whose shape is
solved in the mode, included — prices, risks and reports its calibration
Jacobian.
"""

import datetime
import math

import pytest

import helixio as hlx

from support import on

D = datetime.date
REFERENCE = D(2026, 1, 1)
PILLARS = [
    (D(2027, 1, 1), 0.9700),
    (D(2029, 1, 1), 0.9000),
    (D(2031, 1, 1), 0.8400),
    (D(2036, 1, 1), 0.7000),
]
IDX = "USD-SOFR"

RECORDING = [
    "loglinear",
    "backwardflat",
    "forwardflat",
    "linearzero",
    "naturalcubic",
    "notaknotcubic",
]
MONOTONE = ["monotoneconvex", "monotonecubic", "akima", "kruger"]


def curve(scheme, **kw) -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(REFERENCE, PILLARS, interpolation=scheme, **kw)


def test_every_scheme_is_nameable_and_reproduces_its_pillars():
    for scheme in RECORDING + MONOTONE:
        c = curve(scheme)
        assert c.interpolation().code() == scheme
        assert c.parameter_count() == len(PILLARS)
        for date, df in PILLARS:
            assert c.discount(date) == pytest.approx(df, rel=1e-12), scheme
    # The two schemes that carry parameters are given as values.
    scheme = hlx.curves.Interpolation
    assert curve(scheme.tension_spline(2.0)).interpolation().code() == "tensionspline"
    assert curve(scheme.clamped_cubic(-0.03, -0.04)).interpolation().code() == "clampedcubic"


def test_the_default_is_log_linear():
    """A curve built without naming a scheme reads log-linear."""
    plain = hlx.curves.DiscountCurve(REFERENCE, PILLARS)
    assert plain.interpolation().code() == "loglinear"
    named = curve("loglinear")
    for at in [D(2026, 7, 1), D(2028, 3, 15), D(2033, 9, 1)]:
        assert plain.discount(at) == named.discount(at)


def test_the_schemes_differ_between_pillars():
    at = D(2030, 6, 1)
    seen = {s: curve(s).discount(at) for s in RECORDING + MONOTONE}
    assert len(set(seen.values())) > 4, f"schemes collapsed onto each other: {seen}"
    # Bounds are inclusive: forwardflat holds the left pillar's own value
    # across the segment, and here that pillar is 0.90 exactly.
    for scheme, df in seen.items():
        assert 0.80 <= df <= 0.90, f"{scheme} left the bracket: {df}"


def test_an_unknown_spelling_names_the_known_set():
    # The rejection is the core's own, forwarded rather than restated: it quotes
    # the offending spelling and lists the schemes from `Interpolation::ALL`.
    with pytest.raises(ValueError, match="unknown interpolation scheme"):
        curve("nonesuch")
    with pytest.raises(ValueError, match="nonesuch"):
        curve("nonesuch")
    with pytest.raises(ValueError, match="naturalcubic"):
        curve("nonesuch")


def test_scheme_parameters_are_required_and_not_silently_ignored():
    # A bare spelling has nowhere to state the values, so it is refused
    # naming the constructor that takes them.
    with pytest.raises(ValueError, match=r"Interpolation\.tension_spline\(sigma\)"):
        curve("tensionspline")
    with pytest.raises(ValueError, match=r"Interpolation\.clamped_cubic\(left, right\)"):
        curve("clampedcubic")
    # The separate keywords are gone from every signature that had them.
    with pytest.raises(TypeError, match="tension"):
        curve("naturalcubic", tension=2.0)
    with pytest.raises(TypeError, match="end_slopes"):
        curve("naturalcubic", end_slopes=(0.0, 0.0))
    with pytest.raises(TypeError, match="tension"):
        hlx.calibration.curve(REFERENCE, _calibration_instruments(), tension=2.0)
    with pytest.raises(TypeError, match="tension"):
        hlx.calibration.smoothed_curve(REFERENCE, _calibration_instruments(), smoothness=1.0, tension=2.0)
    with pytest.raises(TypeError, match="end_slopes"):
        hlx.calibration.joint_curves(REFERENCE, [], end_slopes=(0.0, 0.0))
    with pytest.raises(TypeError, match="tension"):
        hlx.MarketContext(REFERENCE).with_curve_helpers([], tension=2.0)
    with pytest.raises(TypeError, match="tension"):
        hlx.MarketContext(REFERENCE).with_recipe_quotes("USD", {}, tension=2.0)
    # A degenerate parameter is refused, not clamped.
    with pytest.raises(ValueError, match="finite and positive"):
        curve(hlx.curves.Interpolation.tension_spline(0.0))


def _book_and_market(scheme: str, **kw):
    c = curve(scheme, **kw)
    m = hlx.MarketContext(REFERENCE).with_discount("USD", c).with_projection(IDX, c)
    swap = hlx.products.vanilla_swap(
        "USD", REFERENCE, D(2031, 1, 1), fixed_rate=0.0320, index=IDX, notional=10_000_000.0, side="receiver"
    )
    return hlx.Book().add("RATES-001", swap, 1.0), m


def test_a_recording_scheme_prices_and_risks():
    for scheme in RECORDING:
        book, m = _book_and_market(scheme)
        assert math.isfinite(on(book, m).npv()), scheme
        rows = on(book, m).report(["delta:rate:zero:ladder"]).to_dict()
        assert any(v != 0.0 for v in rows["value"]), scheme


def test_a_monotone_scheme_prices_and_risks():
    """The limiters solve their shape in the mode, so a risk pass reads back a
    ladder rather than refusing."""
    for scheme in MONOTONE:
        book, m = _book_and_market(scheme)
        assert math.isfinite(on(book, m).npv()), scheme
        rows = on(book, m).report(["delta:rate:zero:ladder"]).to_dict()
        assert len(rows["value"]) >= 4, scheme
        assert any(v != 0.0 for v in rows["value"]), scheme


# --- calibration under a scheme -------------------------------------------------

def _calibration_instruments():
    return [
        (D(2026 + y, 1, 1), hlx.products.vanilla_swap("USD", REFERENCE, D(2026 + y, 1, 1), fixed_rate=r, index=IDX, notional=1e7, side="receiver"), r)
        for y, r in [(1, 0.0410), (2, 0.0395), (3, 0.0388), (5, 0.0382), (10, 0.0390)]
    ]


# `backwardflat` holds the *right* pillar's zero rate across a segment and is
# therefore not left-continuous at interior pillars — the module doc says so.
# A ladder whose coupons pay on its pillars bootstraps under it (the Rust
# tie-out does); one with a payment lag does not, because the lagged flows land
# on the far side of a jump that the pillar being solved is moving. Recorded as
# a known limitation below rather than quietly dropped from the sweep.
CALIBRATES = [s for s in RECORDING + MONOTONE if s != "backwardflat"]


def test_a_ladder_solves_under_every_scheme_that_carries_one():
    calibration_instruments = _calibration_instruments()
    for scheme in CALIBRATES:
        cal = hlx.calibration.curve(REFERENCE, calibration_instruments, interpolation=scheme)
        assert cal.interpolation().code() == scheme
        assert cal.curve().interpolation().code() == scheme
        worst = max(abs(r) for r in cal.solves()["residual"])
        assert worst < 1e-6, f"{scheme} left residual {worst}"


def test_backward_flat_will_not_carry_a_lagged_ladder():
    """The known limitation, pinned so it cannot change unnoticed.

    If this test fails because the calibration *succeeds*, the scheme belongs
    in `CALIBRATES`.
    """
    with pytest.raises(hlx.CalibrationError):
        hlx.calibration.curve(REFERENCE, _calibration_instruments(), interpolation="backwardflat")


def test_the_calibration_default_is_unchanged():
    calibration_instruments = _calibration_instruments()
    plain = hlx.calibration.curve(REFERENCE, calibration_instruments)
    named = hlx.calibration.curve(REFERENCE, calibration_instruments, interpolation="loglinear")
    assert plain.interpolation().code() == "loglinear"
    for at in [D(2027, 6, 1), D(2031, 3, 15), D(2035, 1, 1)]:
        assert plain.curve().discount(at) == named.curve().discount(at)


def test_the_dual_curve_ladder_takes_a_scheme_too():
    calibration_instruments = _calibration_instruments()
    disc = hlx.calibration.curve(REFERENCE, calibration_instruments).curve()
    proj = hlx.calibration.curve(REFERENCE, calibration_instruments, discount=disc, interpolation="naturalcubic")
    assert proj.interpolation().code() == "naturalcubic"
    assert max(abs(r) for r in proj.solves()["residual"]) < 1e-6


def test_calibration_refuses_an_unknown_scheme():
    with pytest.raises(ValueError, match="unknown interpolation scheme"):
        hlx.calibration.curve(REFERENCE, _calibration_instruments(), interpolation="nonesuch")
    with pytest.raises(ValueError, match="tension_spline"):
        hlx.calibration.curve(REFERENCE, _calibration_instruments(), interpolation="tensionspline")
    tense = hlx.calibration.curve(REFERENCE, _calibration_instruments(), interpolation=hlx.curves.Interpolation.tension_spline(2.0))
    assert tense.interpolation().code() == "tensionspline"
    assert max(abs(r) for r in tense.solves()["residual"]) < 1e-6


def test_a_monotone_scheme_reports_its_calibration_jacobian():
    """Its coefficients are solved in the mode, so the Jacobian taken through
    them is the calibration's own, and par risk can be stated."""
    calibration_instruments = _calibration_instruments()
    for scheme in MONOTONE:
        cal = hlx.calibration.curve(REFERENCE, calibration_instruments, interpolation=scheme)
        assert max(abs(r) for r in cal.solves()["residual"]) < 1e-6
        assert len(cal.jacobian()) == len(calibration_instruments), scheme
        assert len(cal.calibration_instruments()) == len(calibration_instruments), scheme


def test_a_recording_scheme_still_reports_one():
    calibration_instruments = _calibration_instruments()
    for scheme in ["loglinear", "naturalcubic"]:
        cal = hlx.calibration.curve(REFERENCE, calibration_instruments, interpolation=scheme)
        jac = cal.jacobian()
        assert len(jac) == len(calibration_instruments)
        assert len(cal.calibration_instruments()) == len(calibration_instruments)


# --- mixed interpolation --------------------------------------------------------

def mixed(short: str, long: str, changeover=D(2029, 1, 1)) -> hlx.curves.DiscountCurve:
    return hlx.curves.DiscountCurve(
        REFERENCE, PILLARS, interpolation=short,
        long_interpolation=long, changeover=changeover,
    )


def test_a_curve_reads_under_two_schemes():
    c = mixed("loglinear", "naturalcubic")
    assert c.interpolation().code() == "loglinear"
    assert c.long_interpolation() == (hlx.curves.Interpolation.NaturalCubic, D(2029, 1, 1))
    # Every pillar still reproduces, the changeover included.
    for date, df in PILLARS:
        assert c.discount(date) == pytest.approx(df, rel=1e-12)


def test_the_sides_actually_differ():
    """A mixed curve is not either of its halves read whole."""
    at_short, at_long = D(2028, 1, 1), D(2033, 1, 1)
    m = mixed("loglinear", "naturalcubic")
    short_only = curve("loglinear")
    long_only = curve("naturalcubic")
    # Short side follows the short scheme; long side follows neither whole curve.
    assert m.discount(at_short) == pytest.approx(short_only.discount(at_short), rel=1e-12)
    assert m.discount(at_long) != pytest.approx(long_only.discount(at_long), rel=1e-9)


def test_a_plain_curve_reports_no_second_scheme():
    assert curve("loglinear").long_interpolation() is None


def test_the_two_arguments_arrive_together_or_not_at_all():
    with pytest.raises(ValueError, match="needs a `changeover`"):
        hlx.curves.DiscountCurve(REFERENCE, PILLARS, long_interpolation="naturalcubic")
    with pytest.raises(ValueError, match="needs a `long_interpolation`"):
        hlx.curves.DiscountCurve(REFERENCE, PILLARS, changeover=D(2029, 1, 1))


def test_a_changeover_off_the_pillars_is_refused():
    with pytest.raises(ValueError, match="must be one of the curve's own pillars"):
        mixed("loglinear", "naturalcubic", changeover=D(2030, 6, 1))


def test_a_mixed_curve_with_a_monotone_side_risks():
    """Prices and risks under any pairing, a monotone side included."""
    for short, long in [("loglinear", "monotoneconvex"), ("akima", "naturalcubic")]:
        c = mixed(short, long)
        m = hlx.MarketContext(REFERENCE).with_discount("USD", c).with_projection(IDX, c)
        swap = hlx.products.vanilla_swap("USD", REFERENCE, D(2031, 1, 1), fixed_rate=0.0320, index=IDX, notional=10_000_000.0, side="receiver")
        book = hlx.Book().add("RATES-001", swap, 1.0)
        assert on(book, m).npv() == on(book, m).npv()  # prices, not NaN
        rows = on(book, m).report(["delta:rate:zero:ladder"]).to_dict()
        assert any(v != 0.0 for v in rows["value"]), (short, long)


# --- the scheme as a value -----------------------------------------------------


def test_a_typed_scheme_carries_its_parameters():
    from helixio.curves import Interpolation

    ref = datetime.date(2026, 1, 1)
    pillars = [(datetime.date(2027, 1, 1), 0.97), (datetime.date(2029, 1, 1), 0.90), (datetime.date(2031, 1, 1), 0.84), (datetime.date(2036, 1, 1), 0.70)]
    typed = hlx.curves.DiscountCurve(ref, pillars, Interpolation.tension_spline(2.0))
    other = hlx.curves.DiscountCurve(ref, pillars, Interpolation.tension_spline(8.0))
    at = datetime.date(2028, 3, 17)
    assert typed.discount(at) != other.discount(at)
    assert typed.interpolation().code() == other.interpolation().code() == "tensionspline"
    clamped = hlx.curves.DiscountCurve(ref, pillars, Interpolation.clamped_cubic(-0.03, -0.04))
    assert clamped.discount(at) != hlx.curves.DiscountCurve(ref, pillars, Interpolation.clamped_cubic(-0.01, -0.04)).discount(at)
    assert hlx.curves.DiscountCurve(ref, pillars, Interpolation.NaturalCubic).interpolation().code() == "naturalcubic"
    # the value and the members print and read back
    assert repr(Interpolation.tension_spline(2.0)) == "Interpolation.tension_spline(2.0)"
    assert repr(Interpolation.clamped_cubic(-0.03, -0.04)) == "Interpolation.clamped_cubic(-0.03, -0.04)"
    assert repr(Interpolation.NaturalCubic) == "Interpolation.NaturalCubic"
    assert Interpolation("naturalcubic") == Interpolation.NaturalCubic
    assert Interpolation.tension_spline(2.0) == Interpolation.tension_spline(2.0) != Interpolation.tension_spline(3.0)
    assert Interpolation.NaturalCubic != "naturalcubic"
    with pytest.raises(ValueError, match="tension_spline"):
        Interpolation("tensionspline")
    with pytest.raises(ValueError, match="clamped_cubic"):
        Interpolation("clampedcubic")
    # the common surface: listing, parsing and hashing by value
    assert Interpolation.NaturalCubic in Interpolation.members()
    assert Interpolation.parse("natural_cubic") == Interpolation.NaturalCubic
    assert {Interpolation.tension_spline(2.0): 1}[Interpolation.tension_spline(2.0)] == 1
    # the long scheme takes the value too
    mixed = hlx.curves.DiscountCurve(ref, pillars, Interpolation.LogLinear, long_interpolation=Interpolation.NaturalCubic, changeover=datetime.date(2029, 1, 1))
    assert mixed.long_interpolation() == (hlx.curves.Interpolation.NaturalCubic, datetime.date(2029, 1, 1))
    with pytest.raises(ValueError, match="Interpolation"):
        hlx.curves.DiscountCurve(ref, pillars, 3)


def test_a_scheme_reads_on_knots_what_its_curve_reads():
    """`Interpolation.read_log_df` on a curve's own knots is the curve's log
    discount factor, between pillars and past the last, for every scheme; and
    malformed knots are refused by name, from the core."""
    import math

    taus = [(date - REFERENCE).days / 365.0 for date, _ in PILLARS]
    ys = [math.log(df) for _, df in PILLARS]
    for code in RECORDING + MONOTONE:
        scheme = hlx.curves.Interpolation(code)
        c = curve(code)
        for date in (D(2026, 7, 1), D(2028, 3, 15), D(2033, 9, 9), D(2040, 1, 1)):
            tau = (date - REFERENCE).days / 365.0
            assert scheme.read_log_df(taus, ys, tau) == pytest.approx(math.log(c.discount(date)), abs=1e-14), (code, date)
    tension = hlx.curves.Interpolation.tension_spline(2.0)
    assert tension.read_log_df(taus, ys, 4.0) == pytest.approx(
        math.log(curve(tension).discount(D(2029, 12, 31))), abs=1e-14
    )
    natural = hlx.curves.Interpolation.NaturalCubic
    with pytest.raises(ValueError, match="length"):
        natural.read_log_df([1.0, 2.0], [-0.01], 1.0)
    with pytest.raises(ValueError, match="increasing"):
        natural.read_log_df([2.0, 1.0], [-0.01, -0.02], 1.0)
    with pytest.raises(ValueError, match="anchor"):
        natural.read_log_df([1.0], [-0.01], -0.5)


def test_a_calibration_names_the_engine_that_built_its_jacobian():
    engine = hlx.calibration.curve(REFERENCE, _calibration_instruments()).jacobian_engine()
    assert isinstance(engine, hlx.calibration.JacobianEngine)
    assert engine == hlx.calibration.JacobianEngine.Lanes or (engine.code() == "reverse" and engine.sweeps() >= 1)
    assert hlx.calibration.JacobianEngine.Lanes.sweeps() is None and str(hlx.calibration.JacobianEngine.Lanes) == "lanes"
