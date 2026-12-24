//! An option's model value change between two times, split by cause.

use jiff::Timestamp;

use crate::instruments::listed_option::{ListedOption, OptionMarket};
use crate::qad::SecondOrderForward;

/// Why the opening size of an option changed in value.
///
/// The model part is a European Black-76 value read from the markets given at
/// each end. `theta`, `delta`, `gamma`, `vega`, `volga`, `cross`,
/// `discounting` and `higher_order` sum to `model_move`, and `model_move` and
/// `basis_move` sum to the position's `opening_move`, which is read from marks.
/// Every amount is for the opening size, in the settlement asset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionMove {
    /// The change in model value.
    pub model_move: f64,
    /// Time passing alone, by full revaluation with the forward and volatility
    /// held.
    pub theta: f64,
    /// The forward's move, to first order.
    pub delta: f64,
    /// The forward's move, to second order.
    pub gamma: f64,
    /// The volatility's move, to first order.
    pub vega: f64,
    /// The volatility's move, to second order.
    pub volga: f64,
    /// Forward with volatility, forward with time and volatility with time, to
    /// second order.
    pub cross: f64,
    /// The discount factor's move, on the opening value.
    pub discounting: f64,
    /// The rest of the model's change: terms beyond second order, and
    /// discounting combined with the other moves.
    pub higher_order: f64,
    /// The change in mark less model.
    pub basis_move: f64,
    /// The model price at the start, per unit of the underlying.
    pub opening_model_price: f64,
    /// The model price at the end, per unit of the underlying.
    pub closing_model_price: f64,
}

/// Splits the change in `option`'s model value on `quantity` contracts, with
/// `marked` the same size's change by its marks. Both markets are checked and
/// `start <= end <= expiry`.
pub(super) fn option_move(
    option: &ListedOption,
    quantity: f64,
    marked: f64,
    (opening, start): (&OptionMarket, Timestamp),
    (closing, end): (&OptionMarket, Timestamp),
) -> OptionMove {
    let (years, years_left) = (option.expiry_years(start), option.expiry_years(end));
    // With no time left the volatility is not read, so it has not moved.
    let closing_vol = if years_left > 0.0 {
        closing.vol
    } else {
        opening.vol
    };
    let by = [
        closing.forward - opening.forward,
        closing_vol - opening.vol,
        years_left - years,
    ];
    let base = option.undiscounted(opening.forward, opening.vol, years);
    // One pass along a direction gives dᵀ∇ and dᵀHd with no bump.
    let along = |[forward, vol, time]: [bool; 3]| {
        let lift =
            |x, d: f64, on| SecondOrderForward::with_derivatives(x, if on { d } else { 0.0 }, 0.0);
        let value = option.undiscounted(
            lift(opening.forward, by[0], forward),
            lift(opening.vol, by[1], vol),
            lift(years, by[2], time),
        );
        (value.first_derivative(), 0.5 * value.second_derivative())
    };
    let (delta, gamma) = along([true, false, false]);
    let (vega, volga) = along([false, true, false]);
    let (_, time_only) = along([false, false, true]);
    let (_, together) = along([true, true, true]);
    let theta = option.undiscounted(opening.forward, opening.vol, years_left) - base;
    let cross = together - gamma - volga - time_only;

    let closing_value = option.undiscounted(closing.forward, closing_vol, years_left);
    let opening_model_price = opening.discount * base;
    let closing_model_price = closing.discount * closing_value;
    let size = |price| option.notional(quantity, price);
    let scaled = |price: f64| size(opening.discount * price);
    let model_move = size(closing_model_price - opening_model_price);
    let discounting = size((closing.discount - opening.discount) * base);
    let named = [theta, delta, gamma, vega, volga, cross].map(scaled);
    let [theta, delta, gamma, vega, volga, cross] = named;
    OptionMove {
        model_move,
        theta,
        delta,
        gamma,
        vega,
        volga,
        cross,
        discounting,
        higher_order: model_move - named.iter().sum::<f64>() - discounting,
        basis_move: marked - model_move,
        opening_model_price,
        closing_model_price,
    }
}
