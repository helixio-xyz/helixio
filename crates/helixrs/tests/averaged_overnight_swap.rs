//! The averaged-overnight swap: a whole product, built and priced on the
//! ordinary seam, differing from its compounded twin by the accumulation alone.
//!
//! USD Fed Funds is the market this exists for. `USD-EFFR-OIS` and
//! `USD-EFFR-AVERAGED-OIS` name the same index, the same calendar, the same
//! frequencies and the same lags; the only column that differs is how the
//! floating leg turns its daily prints into a coupon rate. So a difference in
//! price between two swaps built from those two templates has exactly one
//! possible cause, which is what makes it worth asserting.

use crate::common::d;
use jiff::civil::Date;

use helixrs::{
    AccrualCompounding, AnyTemplate, Curve, FixingStore, FxRates, PiecewiseDiscount, PricingView,
};

use helixrs::statics::templates::registry as template_registry;

use helixrs::{
    AnyInstrument, Priceable, swap_builder_on_index, swap_builder_on_overnight_template,
};

fn reference() -> Date {
    d(2026, 1, 2)
}
fn effective() -> Date {
    d(2026, 1, 6)
}
fn termination() -> Date {
    d(2031, 1, 6)
}

/// A USD curve steep enough that the accumulation has something to bite on.
fn curve() -> Curve {
    Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            reference(),
            &[
                (d(2027, 1, 4), 0.9590),
                (d(2029, 1, 2), 0.8830),
                (d(2031, 1, 2), 0.8020),
                (d(2036, 1, 2), 0.6350),
            ],
        )
        .expect("well formed"),
    )
}

fn swap_from_template(code: &str) -> AnyInstrument {
    swap_builder_on_overnight_template(effective(), termination(), code)
        .expect("a registered swap template")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.0425)
        .build()
        .expect("well specified")
}

/// The template supplies the accumulation, so a leg builder is never
/// told twice what convention it is following.
#[test]
fn the_templates_differ_in_the_accumulation_and_nothing_else() {
    let Some(AnyTemplate::Ois(compounded)) = template_registry::lookup("USD-EFFR-OIS") else {
        panic!("USD-EFFR-OIS should be registered");
    };
    let Some(AnyTemplate::Ois(averaged)) = template_registry::lookup("USD-EFFR-AVERAGED-OIS")
    else {
        panic!("USD-EFFR-AVERAGED-OIS should be registered");
    };

    assert_eq!(compounded.accumulation, AccrualCompounding::Compounded);
    assert_eq!(averaged.accumulation, AccrualCompounding::Simple);

    // Every other column agrees — which is what makes the pricing test below
    // an assertion about the accumulation rather than about conventions.
    assert_eq!(compounded.index.name, averaged.index.name);
    assert_eq!(compounded.index.currency, averaged.index.currency);
    assert_eq!(compounded.fixed_day_count, averaged.fixed_day_count);
    assert_eq!(compounded.fixed_frequency, averaged.fixed_frequency);
    assert_eq!(
        compounded.business_day_convention,
        averaged.business_day_convention
    );
    assert_eq!(compounded.roll, averaged.roll);
    assert_eq!(compounded.spot_lag, averaged.spot_lag);
    assert_eq!(compounded.payment_lag, averaged.payment_lag);
    assert_eq!(compounded.end_of_month, averaged.end_of_month);
    assert_eq!(compounded.calendar.name(), averaged.calendar.name());
}

/// The averaged swap builds and prices through the ordinary seam.
#[test]
fn the_averaged_swap_prices_on_the_ordinary_seam() {
    let curve = curve();
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let view = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);

    let swap = swap_from_template("USD-EFFR-AVERAGED-OIS");
    let npv = Priceable::npv(&swap, &view).expect("prices");
    let par = Priceable::par_rate(&swap, &view).expect("a par rate");

    assert!(npv.is_finite(), "an averaged OIS should price to a number");
    assert!(
        par > 0.0 && par < 0.20,
        "a par rate off this curve should be an ordinary rate, got {par}"
    );
}

/// The two swaps differ, and the difference is the accumulation.
///
/// Averaging a positive rate strip gives less than compounding it, every day,
/// so a *receiver* of the averaged floating leg is worth strictly less. The
/// direction is asserted, not just the inequality: a wiring mistake that
/// swapped the two branches would still produce "a difference".
#[test]
fn averaged_and_compounded_swaps_differ_by_the_accumulation_alone() {
    let curve = curve();
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let view = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);

    let compounded = swap_from_template("USD-EFFR-OIS");
    let averaged = swap_from_template("USD-EFFR-AVERAGED-OIS");

    let par_compounded = Priceable::par_rate(&compounded, &view).expect("a par rate");
    let par_averaged = Priceable::par_rate(&averaged, &view).expect("a par rate");

    assert!(
        par_averaged < par_compounded,
        "averaging a positive strip yields less than compounding it, so the \
         par fixed rate against it must be lower: averaged {par_averaged}, \
         compounded {par_compounded}"
    );
    // Five years at ~4%: tens of basis points, not fractions of one and not
    // a whole percent.
    let gap = par_compounded - par_averaged;
    assert!(
        gap > 1e-4 && gap < 1e-2,
        "the gap {gap} should be tens of basis points over five years"
    );
}

/// The index seam reaches the compounded template — naming an index cannot
/// pick an accumulation, and does not silently try to.
#[test]
fn the_index_seam_still_yields_the_compounded_swap() {
    let curve = curve();
    let fixings = FixingStore::new();
    let fx = FxRates::new();
    let view = PricingView::<f64>::discounted_by(usd_key(), &curve, &fixings, &fx);

    let by_index = swap_builder_on_index(effective(), termination(), "USD-EFFR")
        .expect("a registered index")
        .with_notional(10_000_000.0)
        .with_fixed_rate(0.0425)
        .build()
        .expect("well specified");
    let by_template = swap_from_template("USD-EFFR-OIS");

    assert_eq!(
        Priceable::par_rate(&by_index, &view).expect("a par rate"),
        Priceable::par_rate(&by_template, &view).expect("a par rate")
    );
}

/// The collateral key a directly-built pricing view declares. These fixtures
/// hold their curve rather than resolving it, so the key names the pin they
/// would have used. `'static` because the view borrows it.
fn usd_key() -> &'static helixrs::CollateralSpec {
    static KEY: std::sync::OnceLock<helixrs::CollateralSpec> = std::sync::OnceLock::new();
    KEY.get_or_init(|| "USD".parse().expect("total"))
}
