"""Public callback contracts, independent closed forms and failure recovery."""
import math
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier

import pytest

import helixio.qad
from helixio import qad


def test_scalar_entry_points():
    assert helixio.qad is qad
    assert qad.derivative(lambda t: t**2, 0) == 0
    assert qad.second_derivative(lambda t: t**2, 0) == 2
    assert qad.second_derivative(lambda t: 7, 4) == 0
    assert qad.derivative(lambda t: t, 3) == 1


@pytest.mark.parametrize("formula,x,slope,curvature", [
    (lambda t: +t + (2 - t) - (-t), 3, 1, 0),
    (lambda t: 3 + 2 * t - t / 4, 3, 1.75, 0),
    (lambda t: 8 / t, 2, -2, 2),
    (lambda t: t**3, -2, 12, -12),
    (lambda t: t**-1, 2, -0.25, 0.25),
    (lambda t: t**0.5, 4, 0.25, -1/32),
    (lambda t: 2**t, 1, 2*math.log(2), 2*math.log(2)**2),
    (lambda t: t**t, 1, 1, 2),
    (lambda t: 3 * qad.exponential(-2 * t), 0, -6, 12),
])
def test_arithmetic(formula, x, slope, curvature):
    assert qad.derivative(formula, x) == pytest.approx(slope, abs=1e-12)
    assert qad.second_derivative(formula, x) == pytest.approx(curvature, abs=1e-12)


def test_branch_is_chosen_by_value_every_time():
    def branch(x):
        assert x == x and x <= x and x >= x and x != x + 1
        return abs(x) if 1 > x else x*x

    assert [qad.derivative(branch, t) for t in (-2, 0, 2)] == [-1, 1, 4]


@pytest.mark.parametrize("func,x,value,slope,curvature", [
    (qad.exponential, 0, 1, 1, 1),
    (qad.ln, 1, 0, 1, -1),
    (qad.sqrt, 4, 2, 0.25, -1/32),
    (qad.cos, 0, 1, 0, -1),
    (qad.sin, 0, 0, 1, 0),
    (qad.normal_density, 0, 1/math.sqrt(math.tau), 0, -1/math.sqrt(math.tau)),
    (qad.normal_cdf, 0, 0.5, 1/math.sqrt(math.tau), 0),
    (qad.normal_quantile, 0.5, 0, math.sqrt(math.tau), 0),
])
def test_elementaries(func, x, value, slope, curvature):
    assert func(x) == pytest.approx(value, rel=1e-12, abs=1e-12)
    assert qad.derivative(func, x) == pytest.approx(slope, rel=1e-12, abs=1e-12)
    assert qad.second_derivative(func, x) == pytest.approx(curvature, rel=1e-12, abs=1e-12)


@pytest.mark.parametrize("formula,error,part", [
    (float, TypeError, "float"),
    (math.sin, TypeError, "float"),
    (lambda x: [x], TypeError, "scalar"),
    (lambda x: x + True, TypeError, "operand"),
    (lambda x: x / 0, ValueError, "division"),
    (lambda x: (-x)**0.5, ValueError, "positive"),
    (lambda x: qad.ln(-x), ValueError, "ln"),
    (lambda x: qad.sqrt(-x), ValueError, "sqrt"),
    (lambda x: qad.normal_quantile(x), ValueError, "normal_quantile"),
    (lambda x: x * math.inf, ValueError, "operand"),
    (lambda x: math.nan, ValueError, "output"),
])
def test_invalid_operations(formula, error, part):
    with pytest.raises(error, match=part):
        qad.derivative(formula, 1)


def test_callback_cleanup():
    saved = []
    exc = LookupError("inside callback")

    def broken(x):
        assert repr(x) == "QadScalar(1.0)"
        saved.append(x**2)
        raise exc

    with pytest.raises(LookupError) as failure:
        qad.derivative(broken, 1)
    assert failure.value is exc
    assert repr(saved[0]) == "QadScalar(expired)"
    with pytest.raises(RuntimeError):
        saved[0] + 1
    with pytest.raises(RuntimeError):
        qad.derivative(lambda x: x + saved[0], 1)

    def nested(x):
        with pytest.raises(RuntimeError):
            qad.derivative(abs, 4)
        return x**2

    assert qad.derivative(nested, 3) == 6


def test_concurrent_evaluations():
    ready = Barrier(2, timeout=10)
    operands = {}

    def evaluate(i):
        def formula(x):
            operands[i] = x
            ready.wait()
            with pytest.raises(RuntimeError):
                x + operands[1-i]
            ready.wait()
            return x*x
        return qad.derivative(formula, i+1)

    with ThreadPoolExecutor(2) as pool:
        assert list(pool.map(evaluate, [0, 1])) == [2, 4]


def test_gradient_and_unused_inputs():
    def f(x):
        assert isinstance(x, tuple)
        return x[0]**2*x[1]

    assert qad.value_and_gradient(f, [3, 4, 7]) == (36, [24, 9, 0])
    assert qad.gradient(f, (3, 4, 7)) == [24, 9, 0]
    assert qad.value_and_gradient(lambda x: 5, []) == (5, [])
    assert qad.gradient(lambda x: 5, [1, 2]) == [0, 0]
    assert qad.hessian(lambda x: 5, []) == []
    assert qad.hessian_vector_product(lambda x: 5, [], []) == []


@pytest.mark.parametrize("width", [2, 8, 9, 17, 33])
def test_ordered_rows_across_native_modes(width):
    def outputs(x):
        p = x[0]*x[1]
        return p, 7, p

    x = [2, 3] + [0]*(width-2)
    row = [3, 2] + [0]*(width-2)
    v = [1, -2] + [0]*(width-2)
    assert qad.jacobian(outputs, x) == [row, [0]*width, row]
    assert qad.directional_derivative(outputs, x, v) == [-1, 0, -1]
    assert qad.directional_derivative(lambda a: a[0]*a[1], x, v) == -1


def test_empty_shapes():
    assert qad.jacobian(lambda x: (7, 8), []) == [[], []]
    assert qad.jacobian(lambda x: [], [1, 2]) == []
    assert qad.directional_derivative(lambda x: [7], [], []) == [0]


def test_curvature_and_callback_count():
    calls = []

    def f(x):
        calls.append(len(x))
        return x[0]**2*x[1] + x[1]**3

    assert qad.value_and_gradient(f, [2, 3]) == (39, [12, 31])
    assert qad.hessian(f, [2, 3]) == [[6, 4], [4, 18]]
    assert qad.hessian_vector_product(f, [2, 3], [1, -2]) == [-2, -32]
    assert qad.hessian(f, [2, 3, 0])[2] == [0, 0, 0]
    assert calls == [2, 2, 2, 3]
    assert qad.hessian_vector_product(lambda a: a[0]**2, [0], [3]) == [6]


def test_product_large_dimension():
    # A dense 50,000 by 50,000 matrix would require 20 GB.
    n = 50_000
    result = qad.hessian_vector_product(lambda x: x[0]*x[-1], [1]*n, [2]*n)
    assert len(result) == n and result[0] == result[-1] == 2 and sum(result) == 4


@pytest.mark.parametrize("func", [qad.hessian_vector_product, qad.directional_derivative])
def test_direction_checked_before_call(func):
    with pytest.raises(ValueError, match="direction.*3.*2"):
        func(lambda x: pytest.fail("callback invoked"), [1, 2, 3], [1, 2])


def test_invalid_shapes_and_reentry():
    with pytest.raises(TypeError, match="scalar"):
        qad.gradient(lambda x: [x[0]], [1])
    with pytest.raises(TypeError, match="list or tuple"):
        qad.jacobian(lambda x: x[0], [1])
    with pytest.raises(ValueError, match=r"x\[1\]"):
        qad.gradient(sum, [1, math.inf])
    with pytest.raises(TypeError, match=r"output\[1\]"):
        qad.jacobian(lambda x: [1, False], [1])

    def nested(x):
        with pytest.raises(RuntimeError):
            qad.gradient(sum, [1])
        return x*x

    assert qad.derivative(nested, 3) == 6


def test_discounted_cash_flow():
    t, r, cash = 2, 0.03, 100
    df = math.exp(-r*t)

    def price(x):
        return x[1]*qad.exponential(-t*x[0])

    value, grad = qad.value_and_gradient(price, [r, cash])
    assert value == pytest.approx(cash*df, rel=1e-12)
    assert grad == pytest.approx([-t*value, df], rel=1e-12)
    h = qad.hessian(price, [r, cash])
    assert h[0] == pytest.approx([t*t*value, -t*df], rel=1e-12)
    assert h[1] == pytest.approx([-t*df, 0], rel=1e-12)
