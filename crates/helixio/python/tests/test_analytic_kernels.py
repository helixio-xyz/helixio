"""The analytic kernels as free functions.

Black-76, Bachelier, the implied-vol inverse,
the normal CDF pair, and the Hull-White payer and receiver closed forms.
"""

import datetime
import math

import pytest

import helixio as hlx

D = datetime.date


def test_the_kernels_invert_and_reconcile():
    call = hlx.models.black76(0.03, 0.025, 0.2, 2.0, "call")
    put = hlx.models.black76(0.03, 0.025, 0.2, 2.0, "put")
    assert call > 0.005 and put > 0.0
    assert abs((call - put) - (0.03 - 0.025)) < 1e-15
    assert abs(hlx.models.black76_implied_vol(call, 0.03, 0.025, 2.0, "call") - 0.2) < 1e-8
    assert hlx.models.black76_implied_vol(-1.0, 0.03, 0.025, 2.0, "call") is None
    with pytest.raises(ValueError):
        hlx.models.black76(-0.01, 0.025, 0.2, 2.0, "call")
    n_call = hlx.models.bachelier(-0.001, 0.002, 0.006, 1.5, "call")
    n_put = hlx.models.bachelier(-0.001, 0.002, 0.006, 1.5, "put")
    assert abs((n_call - n_put) - (-0.001 - 0.002)) < 1e-15
    assert hlx.models.norm_cdf(0.0) == 0.5
    assert abs(hlx.models.norm_cdf(1.959963984540054) - 0.975) < 1e-9
    for p in (0.01, 0.3, 0.5, 0.8, 0.999):
        assert abs(hlx.models.norm_cdf(hlx.models.inv_norm_cdf(p)) - p) < 1e-12


def test_payer_less_receiver_is_the_forward_swap():
    valuation = D(2026, 1, 1)
    dates = [D(2026 + i, 1, 1) for i in range(1, 12)]
    curve = hlx.curves.DiscountCurve(valuation, [(d, math.exp(-0.035 * (d - valuation).days / 365.0)) for d in dates])
    expiry = D(2028, 1, 1)
    pay_dates = [D(2029, 1, 1), D(2030, 1, 1), D(2031, 1, 1), D(2032, 1, 1), D(2033, 1, 1)]
    accruals = [1.0] * 5
    strike = 0.04
    payer = hlx.models.payer_swaption(0.03, 0.01, curve, expiry, pay_dates, accruals, strike)
    receiver = hlx.models.receiver_swaption(0.03, 0.01, curve, expiry, pay_dates, accruals, strike)
    assert payer > 0.0 and receiver > 0.0
    df = curve.discount
    annuity = sum(a * df(d) for a, d in zip(accruals, pay_dates))
    forward_swap = df(expiry) - df(pay_dates[-1]) - strike * annuity
    assert abs((payer - receiver) - forward_swap) < 1e-12
