"""The closed-form option and short-rate machinery, for a caller who reaches
into the model layer directly.

Re-exports from the native extension and defines nothing: a behaviour defined
here would be a behaviour with no Rust twin.
"""

from helixio._core import (
    fx_path_risk,
    BermudanPortfolio,
    Gaussian2,
    HullWhite,
    HullWhiteLattice,
    bachelier,
    bermudan_convergence,
    bermudan_cross_risk,
    bermudan_gaussian,
    bermudan_quote_risk,
    black76,
    black76_implied_vol,
    compounded_oas,
    coupon_bond_option,
    discount_bond_affine,
    instantaneous_forward,
    inv_norm_cdf,
    least_squares_mc,
    norm_cdf,
    payer_swaption,
    ratchet_rates,
    receiver_swaption,
    risk_coordinates,
    sigma_from_price,
    strip_from_callable,
    zero_bond_option,
)

__all__ = [
    "fx_path_risk",
    "BermudanPortfolio",
    "Gaussian2",
    "HullWhite",
    "HullWhiteLattice",
    "bachelier",
    "bermudan_convergence",
    "bermudan_cross_risk",
    "bermudan_gaussian",
    "bermudan_quote_risk",
    "black76",
    "black76_implied_vol",
    "compounded_oas",
    "coupon_bond_option",
    "discount_bond_affine",
    "instantaneous_forward",
    "inv_norm_cdf",
    "least_squares_mc",
    "norm_cdf",
    "payer_swaption",
    "ratchet_rates",
    "receiver_swaption",
    "risk_coordinates",
    "sigma_from_price",
    "strip_from_callable",
    "zero_bond_option",
]
