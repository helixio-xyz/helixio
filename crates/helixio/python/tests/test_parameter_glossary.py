"""One concept has one parameter name.

The glossary in `CONTRIBUTING.md` retires a name where another already says
the same thing: a security's size is `face`, not `nominal`; a P&L's dates
are `start` and `end`, not `as_of1` and `as_of2`. This scans every stub
signature for a retired name and fails naming the function.

A name is retired *everywhere*, or only on the functions where it means the
retired thing — `spread` is a tranche's premium there and a floating margin
elsewhere, so it is listed with the functions it is retired on.

`PENDING` is the work not yet done, by module group. It may only shrink: a
function leaving it without being renamed fails, as does one joining it.
"""

import ast

from source_seam import stub_text

#: Retired wherever it appears: `{name: the glossary name}`.
RETIRED_EVERYWHERE = {
    "nominal": "face",
    "notional_base": "base_amount",
    "point_value": "contract_size",
    "today": "trade_date",
    "issue_date": "issue",
    "as_of1": "start",
    "as_of2": "end",
    "before": "start",
    "after": "end",
    "ccy": "currency",
    "pnl_ccy": "reporting_currency",
    "reporting": "reporting_currency",
    "bdc": "business_day_convention",
    "interp": "interpolation",
    "calc_type": "calc_method",
    "months": "tenor",
    "entity": "reference",
    "entities": "references",
    "identity": "reference",
    "street": "linker_convention",
    "amortizing": "amortising",
}

#: Retired on the functions named: `{name: (glossary name, functions)}`.
RETIRED_ON = {
    "valuation": (
        "trade_date",
        {
            "Template.vanilla_swap",
            "Template.forward_rate_agreement",
            "Template.rate_future",
            "Template.zero_coupon_swap",
            "Template.spot_date",
            "meeting_ois",
        },
    ),
    "delivery": ("value_date", {"fx_option"}),
    "tenor_years": (
        "tenor",
        {
            "credit_default_swap",
            "index_credit_default_swap",
            "credit_linked_note",
            "cdo_tranche",
            "nth_to_default_swap",
            "series_maturity",
        },
    ),
    "margin": ("quoted_margin", {"floating_rate_note"}),
    "stub": (
        "stub_rate",
        {"ibor_leg", "ibor_coupons", "multi_reset_coupon", "multi_reset_leg", "multi_reset_coupons"},
    ),
    "end": ("termination", {"ProductBuilder.with_termination", "ProductBuilder.with_maturity"}),
    "maturity": ("end", {"Template.money_market"}),
    "spread": ("coupon", {"cdo_tranche", "nth_to_default_swap"}),
    "name": ("equity", {"equity_total_return_swap", "equity_option"}),
    "value": (
        "correlation",
        {"MarketContext.with_cms_spread_correlation", "MarketContext.with_basket_correlation"},
    ),
    "credit": (
        "reference",
        {
            "MarketContext.with_credit_curve",
            "MarketContext.with_credit_quotes",
            "MarketContext.quoted_to_upfront",
            "MarketContext.upfront_to_quoted",
            "MarketContext.credit_curve",
            "MarketContext.credit_vols",
            "MarketContext.with_credit_vols",
            "MarketContext.with_credit_intensity",
            "MarketContext.with_fx_credit_correlation",
            "MarketContext.with_credit_crisis",
            "MarketContext.credit_intensity",
            "MarketContext.credit_crisis",
            "MarketContext.fx_credit_correlation",
            "credit_linked_money_market",
            "callable_money_market",
        },
    ),
    "code": (
        "currency",
        {
            "Book.reporting_in",
            "Portfolio.reporting_in",
            "Lens.currency",
            "Template.with_settlement_currency",
        },
    ),
}

#: An expiry given as a number of years is not named as the date is.
YEARS_NOT_A_DATE = ("expiry", "expiry_years")

#: Offenders not yet renamed, by the module group that renames them.
PENDING: dict[str, set[tuple[str, str]]] = {}


def _signatures() -> dict[str, dict[str, str]]:
    """`{qualified name: {parameter: annotation text}}` for the stub."""
    tree = ast.parse(stub_text(200_000))
    found: dict[str, dict[str, str]] = {}

    def record(node: ast.FunctionDef, name: str) -> None:
        args = node.args.posonlyargs + node.args.args + node.args.kwonlyargs
        found[name] = {a.arg: ast.unparse(a.annotation) if a.annotation else "" for a in args}

    for node in tree.body:
        if isinstance(node, ast.FunctionDef):
            record(node, node.name)
        elif isinstance(node, ast.ClassDef):
            for member in node.body:
                if isinstance(member, ast.FunctionDef):
                    record(member, f"{node.name}.{member.name}")
    return found


def offenders(signatures=None) -> dict[tuple[str, str], str]:
    """`{(function, retired parameter): glossary name}`."""
    signatures = _signatures() if signatures is None else signatures
    found = {}
    for function, parameters in signatures.items():
        for parameter, annotation in parameters.items():
            if parameter in RETIRED_EVERYWHERE:
                found[(function, parameter)] = RETIRED_EVERYWHERE[parameter]
            elif parameter in RETIRED_ON and function in RETIRED_ON[parameter][1]:
                found[(function, parameter)] = RETIRED_ON[parameter][0]
            elif parameter == YEARS_NOT_A_DATE[0] and annotation == "float":
                found[(function, parameter)] = YEARS_NOT_A_DATE[1]
    return found


def test_the_scan_reaches_the_stub():
    signatures = _signatures()
    assert len(signatures) > 1000
    assert sum(len(p) for p in signatures.values()) > 3000


def test_a_retired_name_is_caught():
    """Against a signature that uses one, the scan must report it."""
    found = offenders({
        "repo": {"nominal": "float", "face": "float"},
        "cdo_tranche": {"spread": "float"},
        "ibor_coupon": {"spread": "float"},
        "black76": {"expiry": "float"},
        "european_swaption": {"expiry": "datetime.date | str"},
    })
    assert found == {
        ("repo", "nominal"): "face",
        ("cdo_tranche", "spread"): "coupon",
        ("black76", "expiry"): "expiry_years",
    }


def test_no_parameter_uses_a_retired_name():
    found = offenders()
    pending = {pair for group in PENDING.values() for pair in group}
    fresh = sorted(set(found) - pending)
    assert not fresh, "these parameters use a name the glossary retires:\n  " + "\n  ".join(
        f"{function}({parameter}=) is `{found[(function, parameter)]}`" for function, parameter in fresh
    )
    done = sorted(pending - set(found))
    assert not done, f"no longer offenders; drop them from PENDING: {done}"
