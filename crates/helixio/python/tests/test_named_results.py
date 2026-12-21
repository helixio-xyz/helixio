"""A reading that returns several numbers returns them under names.

Each of these returned a tuple or a dict; a caller had to remember an order or
spell a key. The result is now a frozen value whose held numbers are
properties and whose derived numbers are methods.
"""

import datetime as dt

import pytest

import helixio as hlx

D = dt.date
VALUATION = D(2026, 1, 15)


def _zero():
    return hlx.products.zero_coupon_bond("EUR", 108, VALUATION, D(2026, 7, 16), face=1e6, discount_yield=0.03)


def test_a_zeros_quotes_are_read_by_name():
    quotes = hlx.bonds.zero_coupon_quotes(_zero())
    assert isinstance(quotes, hlx.bonds.ZeroCouponQuotes)
    assert quotes.discount_yield == 0.03
    assert 0.0 < quotes.unit_price < 1.0
    assert quotes.money_market_yield > quotes.discount_yield
    assert quotes.bond_equivalent_yield > 0.0 and quotes.quoted_yield > 0.0
    assert quotes == hlx.bonds.zero_coupon_quotes(_zero())
    assert repr(quotes).startswith("ZeroCouponQuotes(unit_price=")


@pytest.mark.parametrize(
    "cls, held, derived",
    [
        (
            "bonds.ZeroCouponQuotes",
            ["unit_price", "discount_yield", "money_market_yield", "bond_equivalent_yield", "quoted_yield"],
            [],
        ),
        ("bonds.RepoMargin", ["exposure", "collateral_value", "required", "excess", "haircut"], []),
        (
            "bonds.LatticeMoments",
            ["clean_price", "first", "second"],
            ["effective_duration", "effective_convexity", "effective_dv01"],
        ),
        ("linker.LinkerInvoice", ["index_ratio", "clean", "accrued", "dirty"], []),
        ("credit.NoteComponents", ["coupons", "redemption", "recovery"], []),
        ("credit.CdsOptionValue", ["npv", "forward", "annuity"], []),
        ("credit.IndexIntrinsic", ["npv", "spread"], []),
    ],
)
def test_a_result_holds_properties_and_computes_methods(cls, held, derived):
    module, name = cls.split(".")
    result = getattr(getattr(hlx, module), name)
    getset = type(type(hlx.bonds.zero_coupon_quotes(_zero())).unit_price)
    for field in held:
        assert isinstance(getattr(result, field), getset), f"{name}.{field} is a property"
    for method in derived:
        member = getattr(result, method)
        assert callable(member) and not isinstance(member, getset), f"{name}.{method} is a method"
    public = {member for member in vars(result) if not member.startswith("_")}
    assert public == set(held) | set(derived)


def test_a_result_is_not_a_sequence():
    """Nothing reads these by position any longer, so nothing can read them in
    the wrong order."""
    quotes = hlx.bonds.zero_coupon_quotes(_zero())
    with pytest.raises(TypeError):
        quotes[0]
    with pytest.raises(TypeError):
        _price, *_rest = quotes
    with pytest.raises(AttributeError):
        quotes.unit_price = 1.0


def test_the_renamed_functions_are_reached_under_one_name_each():
    """A pricer does not read as a constructor, a bond basket is named as its
    equity sibling is, and the exercise decision carries the core's name."""
    assert hasattr(hlx.credit, "cds_option_value") and not hasattr(hlx.credit, "cds_option")
    assert hasattr(hlx.products, "bond_basket_total_return_swap")
    assert hasattr(hlx.products, "equity_basket_total_return_swap")
    assert not hasattr(hlx.products, "basket_total_return_swap")
    assert hasattr(hlx.Instrument, "with_exercise_decision")
    assert not hasattr(hlx.Instrument, "with_fx_exercise")
