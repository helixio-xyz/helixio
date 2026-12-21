"""Linear-rates readings: settlement, futures price and its convexity, the
fair forward rate, and CMS rates and options.

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    cms_coupon_rate,
    cms_option,
    cms_rate,
    cms_spread_coupon_rate,
    cms_spread_option,
    fair_forward_rate,
    fra_settlement,
    futures_convexity,
    futures_price,
    hull_white_convexity_bias,
)

__all__ = [
    "cms_coupon_rate",
    "cms_option",
    "cms_rate",
    "cms_spread_coupon_rate",
    "cms_spread_option",
    "fair_forward_rate",
    "fra_settlement",
    "futures_convexity",
    "futures_price",
    "hull_white_convexity_bias",
]
