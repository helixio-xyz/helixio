"""Check convention errors, calendar adjustments and quote behavior."""

import ast
import datetime

import pytest

import helixio as hlx

import source_seam
from support import on

#: The phrase each vocabulary's refusal uses for itself.
VOCABULARY_PHRASE = {
    "business_day_convention": "business-day convention",
    "roll_convention": "roll convention",
    "vol_convention": "volatility convention",
    "delta_convention": "delta convention",
}

_NONSENSE = "not-a-convention-in-any-vocabulary"
_CAL = hlx.Calendar("USNY")
_D = datetime.date(2026, 1, 5)
_EXPIRY = datetime.date(2027, 1, 1)


def _entry_points():
    """(parameter spelling, a call that passes it the nonsense word)."""
    return [
        ("business_day_convention", lambda: _CAL.adjust(_D, _NONSENSE)),
        ("business_day_convention", lambda: _CAL.advance(_D, "3M", _NONSENSE)),
        ("business_day_convention",
         lambda: _CAL.advance(_D, "3M", _NONSENSE, roll_convention="EOM")),
        ("business_day_convention",
         lambda: hlx.dates.schedule(_D, datetime.date(2031, 1, 5), "6M", _CAL, _NONSENSE)),
        ("business_day_convention",
         lambda: _CAL.settle(_D, 2, business_day_convention=_NONSENSE)),
        ("roll_convention", lambda: hlx.dates.roll(_D, _NONSENSE)),
        ("roll_convention",
         lambda: hlx.dates.schedule(_D, datetime.date(2031, 1, 5), "6M", _CAL,
                                    roll_convention=_NONSENSE)),
        ("roll_convention",
         lambda: _CAL.advance(_D, "3M", roll_convention=_NONSENSE)),
        ("vol_convention",
         lambda: hlx.vols.RateVolSurface([1.0], [1.0], [[0.01]], vol_convention=_NONSENSE)),
        ("vol_convention",
         lambda: hlx.vols.RateVolSurface.smile([1.0], 5.0, [0.01], [[0.01]],
                                               vol_convention=_NONSENSE)),
        ("delta_convention",
         lambda: hlx.vols.FxVolSurface("EUR", "USD", _D, [(_EXPIRY, 0.1, 0.0, 0.0)],
                                       delta_convention=_NONSENSE)),
        ("delta_convention",
         lambda: hlx.vols.fx_delta(1.1, 1.1, 0.1, 1.0, 1.0, _NONSENSE, "call")),
        ("delta_convention",
         lambda: hlx.vols.atm_delta_neutral_strike(1.1, 0.1, 1.0, _NONSENSE)),
    ]


def test_a_convention_parameter_is_refused_by_the_vocabulary_it_names():
    """Every renamed slot, driven with a word nothing accepts."""
    entries = _entry_points()
    assert len(entries) >= 13, "the probe list is not reaching the surface"
    covered = {name for name, _ in entries}
    assert covered == set(VOCABULARY_PHRASE), (
        f"probed {sorted(covered)}, declared {sorted(VOCABULARY_PHRASE)}"
    )

    for name, call in entries:
        with pytest.raises(ValueError) as excinfo:
            call()
        message = str(excinfo.value)
        assert VOCABULARY_PHRASE[name] in message, (
            f"`{name}` was refused by {message!r}, which does not name the "
            f"{VOCABULARY_PHRASE[name]} its spelling claims"
        )


def test_the_two_calendar_adjustments_share_one_vocabulary():
    """`adjust` rolls on the calendar and `settle` over the counting and
    settlement calendars, under the same business-day conventions and the same
    spelling: a value-date roll is an ordinary convention over the days good
    on both."""
    assert _CAL.adjust(_D, "Following") == _CAL.adjust(_D, "following")
    # A zero lag settling against its own calendar is `adjust`, word for word.
    for word in ("FOLLOWING", "MODFOLLOWING", "PRECEDING", "MODPRECEDING"):
        assert _CAL.settle(_D, 0, settlement=_CAL, business_day_convention=word) == _CAL.adjust(_D, word)

    with pytest.raises(ValueError, match="business-day convention"):
        _CAL.settle(_D, 0, business_day_convention="not-a-convention")

def _stub_functions():
    tree = ast.parse(source_seam.stub_text(50_000))
    for node in tree.body:
        if isinstance(node, ast.FunctionDef):
            yield None, node
        if isinstance(node, ast.ClassDef):
            for member in node.body:
                if isinstance(member, ast.FunctionDef):
                    yield node.name, member


#: Calculations whose leading number is the thing computed about, not a term
#: of a contract: a conversion factor is *of* a coupon.
NUMBER_FIRST = {
    "cme_conversion_factor",
    "eurex_conversion_factor",
    "eurex_btp_conversion_factor",
    "eurex_chf_conversion_factor",
    "ice_gilt_conversion_factor",
}


def test_a_product_constructors_numbers_are_keyword_only():
    """After the identifying arguments — the template or currency, the dates,
    the underlying — every number is named at the call: `fixed_rate=0.03,
    notional=1e7` cannot be swapped silently the way two floats in a row can."""
    import helixio.legs as legs
    import helixio.products as products

    # A leg's coupon and strip builders carry the same rate-versus-notional
    # trap, so they are held to the same rule.
    constructors = (set(products.__all__) | set(legs.__all__)) - NUMBER_FIRST
    offenders = []
    for owner, fn in _stub_functions():
        builds = (
            (owner is None and fn.name in constructors)
            or (owner == "Template" and fn.name in constructors)  # a template's own builders
            or (owner == "FixedRateBond" and fn.name == "__init__")
        )
        if builds:
            for a in fn.args.args:
                if a.annotation is not None and ast.unparse(a.annotation) in ("float", "float | None"):
                    offenders.append(f"{owner + '.' if owner else ''}{fn.name}({a.arg})")
    assert not offenders, f"positional numbers on a constructor: {offenders}"


def test_bond_prices_and_default_risk_basis():
    """`price_basis` is clean or dirty, `basis` the risk frame's zero or par,
    and the frame reads its axis as `axis`, as `risk.delta` names it."""
    v = datetime.date(2026, 1, 1)
    bond = hlx.products.fixed_rate_bond(
        "USD", v, datetime.date(2031, 1, 1), coupon=0.04, frequency="SemiAnnual", day_count="30/360"
    )
    settle = datetime.date(2026, 3, 1)
    dirty = bond.price(0.045, settle, price_basis="dirty")
    clean = bond.price(0.045, settle, price_basis="clean")
    assert dirty > clean
    curve = hlx.curves.DiscountCurve.flat(v, 0.04)
    market = hlx.MarketContext(v).with_discount("USD", curve).with_projection("USD-SOFR", curve)
    swap = hlx.products.vanilla_swap(
        "USD", v, datetime.date(2031, 1, 1), fixed_rate=0.03, index="USD-SOFR", notional=1e7, side="receiver"
    )
    frame = on(hlx.Book().add("S", swap, 1.0), market).risk()
    assert frame.read(axis="rate", basis="zero").to_rows() == frame.read("rate").to_rows()
