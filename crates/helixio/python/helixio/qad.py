"""Automatic differentiation of smooth Python formulas.

The callback runs once. Use arithmetic and these math helpers on its operands.
A comparison selects the executed branch. Only that branch is differentiated.
At zero, abs follows the positive branch. An operand expires on return and
cannot be converted to float, shared across threads or used for nested AD.
Pass finite Python floats or ints (excluding bool). Use integer exponents
within the signed 32-bit range, or a positive base for real exponents.
Invalid domains and nonfinite results raise ValueError. Wrong types raise
TypeError. Invalid operand lifetimes raise RuntimeError. Callback exceptions
propagate unchanged. Product methods accepting floats remain value-only.

Vector inputs and directions are lists or tuples. The callback receives an
ordered tuple. Jacobian rows correspond to outputs and columns to inputs.
For twice differentiable scalar functions the Hessian contains unscaled
second derivatives and takes quadratic storage. Use hessian_vector_product
for a single direction. Neither product operation forms the full matrix.

>>> gradient(lambda x: x[0]**2 * x[1], [3, 4])
[24.0, 9.0]
>>> derivative(lambda r: 3 * exponential(-2 * r), 0.0)
-6.0
"""
from helixio._core import (
    QadScalar,
    gradient,
    value_and_gradient,
    jacobian,
    directional_derivative,
    hessian,
    hessian_vector_product,
    derivative,
    second_derivative,
    exponential,
    ln,
    sqrt,
    sin,
    cos,
    normal_density,
    normal_cdf,
    normal_quantile,
)

__all__ = [
    "QadScalar",
    "gradient",
    "value_and_gradient",
    "jacobian",
    "directional_derivative",
    "hessian",
    "hessian_vector_product",
    "derivative",
    "second_derivative",
    "exponential",
    "ln",
    "sqrt",
    "sin",
    "cos",
    "normal_density",
    "normal_cdf",
    "normal_quantile",
]
