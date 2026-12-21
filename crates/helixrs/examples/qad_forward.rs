//! Compare forward derivatives of x²y at (3, 4).

use helixrs::qad::{FirstOrderForward, MultiDirectionForward, Real, SecondOrderForward};

fn evaluate<R: Real>(x: R, y: R) -> R {
    x.clone() * x * y
}

fn main() {
    // Differentiate with respect to x, holding y fixed.
    let x = FirstOrderForward::with_derivative(3.0_f64, 1.0);
    let result = evaluate(x, FirstOrderForward::constant(4.0));
    let value = result.value();
    let dx = result.first_derivative();
    assert_eq!(value, 36.0);
    assert_eq!(result.first_derivative(), 24.0);

    // Carry both derivative orders along that same direction.
    let x = SecondOrderForward::with_derivatives(3.0_f64, 1.0, 0.0);
    let result = evaluate(x, SecondOrderForward::constant(4.0));
    assert_eq!(result.first_derivative(), 24.0);
    let dxx = result.second_derivative();
    assert_eq!(dxx, 8.0);

    // Seed x and y separately. The output follows the seed order.
    let x = MultiDirectionForward::with_derivatives(3.0_f64, [1.0, 0.0]);
    let y = MultiDirectionForward::with_derivatives(4.0_f64, [0.0, 1.0]);
    let result = evaluate(x, y);
    assert_eq!(result.first_derivatives(), &[24.0, 9.0]);
    println!(
        "value = {value}, dx = {dx}, dxx = {dxx}, [dx, dy] = {:?}",
        result.first_derivatives()
    );
}
