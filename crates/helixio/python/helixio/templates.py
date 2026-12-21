"""Convention templates: the registered ones by code, the whole registry as a
table, and the swap and cross-currency templates a caller states. A template
drafts its products through its own methods (`get("USD-SOFR-OIS").vanilla_swap`).

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    SwapLeg,
    TemplateFamily,
    XccyLegSide,
    cross_currency_template as cross_currency,
    swap_conventions,
    swap_template as swap,
    template as get,
    templates as catalogue,
)

__all__ = [
    "SwapLeg",
    "TemplateFamily",
    "XccyLegSide",
    "catalogue",
    "cross_currency",
    "get",
    "swap",
    "swap_conventions",
]
