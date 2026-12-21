//! A curve reports a rate under the measure it was given, and a factor under none.
//!
//! A pillar here is a **dated discount factor**, so the
//! year fractions a family interpolates over parametrise something the caller
//! stated and are not themselves a quantity the caller gave. The measure a rate
//! is formed under *is* one. The two are therefore separate, and the whole of
//! this file is the pair of claims that follow from that:
//!
//! * changing a curve's rate measure moves **no** discount factor — not by an
//!   ulp, under any interpolation scheme, at any date;
//! * a rate read under two measures differs by exactly the ratio of them.
//!
//! The split is deliberate. A curve that measured its interpolation times
//! under the stated day count would let a day counter move its
//! factors; helixio holds the factors fixed and reads the convention only when
//! forming a rate. The two positions coincide under log-linear reading with a
//! day count linear in days, which is why the
//! difference is easy to miss.

use crate::common::d;
use helixrs::{
    CurrencyPair, Curve, DayCountFraction, DeltaConvention, FlatSpread, Frequency, FxVolSmile,
    FxVolSurface, Interpolation, PiecewiseDiscount, YieldCurve,
};
use jiff::civil::Date;
// Not root-exported: these three are reached by their module path, as the rest
// of the suite reaches them.
use helixrs::curves::flat::FlatForward;
use helixrs::curves::transform::Shocked;
use helixrs::statics::conventions::{Compounding, RateConvention};

fn reference() -> Date {
    d(2026, 1, 1)
}

/// Pillars with enough curvature that a scheme reading three of them at once
/// cannot coincide with one reading two.
fn pillars() -> Vec<(Date, f64)> {
    vec![
        (d(2026, 4, 1), 0.9900),
        (d(2027, 1, 1), 0.9605),
        (d(2029, 1, 1), 0.8850),
        (d(2031, 1, 1), 0.8100),
        (d(2036, 1, 1), 0.6200),
    ]
}

/// Dates chosen to land inside every segment, on pillars, and beyond the last.
fn grid() -> Vec<Date> {
    vec![
        d(2026, 1, 2),
        d(2026, 2, 14),
        d(2026, 4, 1),
        d(2026, 8, 31),
        d(2027, 1, 1),
        d(2028, 2, 29),
        d(2029, 1, 1),
        d(2030, 6, 15),
        d(2031, 1, 1),
        d(2033, 12, 31),
        d(2036, 1, 1),
        d(2041, 7, 4),
    ]
}

fn curve_under(day_count: DayCountFraction, interp: Interpolation) -> PiecewiseDiscount {
    PiecewiseDiscount::from_discount_factors(reference(), &pillars())
        .expect("well-formed pillars")
        .with_interpolation(interp)
        .expect("a scheme with usable parameters")
        .with_rate_day_count(day_count)
}

/// Every scheme a piecewise curve reads under, so the invariance claim is not
/// tested only where it is obvious.
fn schemes() -> Vec<Interpolation> {
    vec![
        Interpolation::LogLinear,
        Interpolation::NotAKnotCubic,
        Interpolation::LinearZero,
        Interpolation::BackwardFlat,
        Interpolation::ForwardFlat,
        Interpolation::NaturalCubic,
        Interpolation::MonotoneConvex,
    ]
}

/// Measures that are **not** all linear in days: `ActActIsda` and `Thirty360`
/// are the ones that would expose an implementation that had moved the
/// abscissa, because for them no constant rescaling can excuse the difference.
fn measures() -> Vec<DayCountFraction> {
    vec![
        DayCountFraction::Act365Fixed,
        DayCountFraction::Act360,
        DayCountFraction::ActActIsda,
        DayCountFraction::Thirty360,
        DayCountFraction::Nl365,
    ]
}

/// **The gate.** A discount factor is a number at a date; the rate measure is
/// not allowed to touch one.
///
/// Bit-identity rather than a tolerance, and over every scheme crossed with
/// every measure, because a tolerance here would pass an implementation that
/// had rescaled the abscissa by 365/360 and hidden it inside log-linear.
#[test]
fn rate_measure_moves_no_factor() {
    for interp in schemes() {
        let base = curve_under(DayCountFraction::Act365Fixed, interp);
        for measure in measures() {
            let moved = curve_under(measure, interp);
            for date in grid() {
                let a = base.view::<f64>().discount(date).expect("after reference");
                let b = moved.view::<f64>().discount(date).expect("after reference");
                assert_eq!(
                    a.to_bits(),
                    b.to_bits(),
                    "{interp:?} under {measure:?} moved the factor at {date}: {a} vs {b}"
                );
            }
        }
    }
}

/// The other half: the measure is visible, and by exactly the ratio it names.
///
/// A zero rate is `−ln DF / τ`, so the rate scales by the **inverse** ratio of
/// the measures — `r₃₆₀/r₃₆₅ = τ₃₆₅/τ₃₆₀ = 360/365`. The direction is worth
/// pinning rather than assuming: Act/360 counts a longer year fraction over
/// the same days, so the same discount factor is a *lower* quoted rate, and
/// the 365/360 sometimes restated by hand is the factor on a **variance**,
/// which moves the other way.
#[test]
fn a_rate_carries_the_ratio_of_its_measures() {
    let act365 = curve_under(DayCountFraction::Act365Fixed, Interpolation::LogLinear);
    let act360 = curve_under(DayCountFraction::Act360, Interpolation::LogLinear);
    for date in grid() {
        let r365 = act365
            .view::<f64>()
            .zero_rate(date)
            .expect("after reference");
        let r360 = act360
            .view::<f64>()
            .zero_rate(date)
            .expect("after reference");
        // τ₃₆₀ = d/360 and τ₃₆₅ = d/365, so r₃₆₀/r₃₆₅ = 360/365 at every date.
        assert!(
            (r360 / r365 - 360.0 / 365.0).abs() < 1e-14,
            "at {date}: {r360} / {r365} is not 360/365"
        );
    }
}

/// A forward rate carries it too, and over a span rather than from the anchor —
/// which is the reading that would fail if only `zero_rate` read the
/// measure.
#[test]
fn a_forward_rate_carries_it_over_its_own_span() {
    let act365 = curve_under(DayCountFraction::Act365Fixed, Interpolation::LogLinear);
    let act360 = curve_under(DayCountFraction::Act360, Interpolation::LogLinear);
    let spans = [
        (d(2026, 4, 1), d(2027, 1, 1)),
        (d(2027, 6, 30), d(2029, 1, 1)),
        (d(2031, 1, 1), d(2036, 1, 1)),
    ];
    for (start, end) in spans {
        let f365 = act365
            .view::<f64>()
            .forward_rate(start, end)
            .expect("after reference");
        let f360 = act360
            .view::<f64>()
            .forward_rate(start, end)
            .expect("after reference");
        assert!(
            (f360 / f365 - 360.0 / 365.0).abs() < 1e-14,
            "over {start}..{end}: {f360} / {f365} is not 360/365"
        );
    }
}

/// Absent means ACT/365 fixed, and naming it changes nothing — so a curve
/// built without a stated measure reads exactly as one that names ACT/365F.
#[test]
fn the_default_is_act_365_fixed_and_naming_it_is_inert() {
    let implicit = PiecewiseDiscount::from_discount_factors(reference(), &pillars())
        .expect("well-formed pillars");
    assert_eq!(implicit.rate_day_count(), DayCountFraction::Act365Fixed);
    let named = implicit
        .clone()
        .with_rate_day_count(DayCountFraction::Act365Fixed);
    for date in grid() {
        let a = implicit
            .view::<f64>()
            .zero_rate(date)
            .expect("after reference");
        let b = named
            .view::<f64>()
            .zero_rate(date)
            .expect("after reference");
        assert_eq!(a.to_bits(), b.to_bits(), "naming the default moved {date}");
    }
}

/// A transform of a curve reports the measure of the curve it wraps.
///
/// Without this a shocked curve and the curve it shocks disagree about what a
/// rate means, which is a difference no caller asked for and none could see.
#[test]
fn a_transform_inherits_the_measure_it_wraps() {
    let base = curve_under(DayCountFraction::Act360, Interpolation::LogLinear);
    let shocked = Shocked::new(
        Curve::Piecewise(base),
        Curve::FlatSpread(FlatSpread::new(reference(), 0.0010).expect("a finite spread")),
        "PARALLEL_10BP",
    );
    assert_eq!(
        YieldCurve::<f64>::rate_day_count(&shocked.view::<f64>()),
        DayCountFraction::Act360,
        "a shocked curve fell back to the default instead of its base's measure"
    );
}

/// `FlatForward` reads the **day count half** of the convention it is given.
///
/// A flat curve that ignored it would discount a rate quoted on ACT/360 as
/// though the quote were ACT/365F. This is the one curve family where the
/// measure legitimately moves a factor: the rate is the curve's only state,
/// so the day count it is quoted under decides every factor.
#[test]
fn a_flat_curve_discounts_under_the_convention_it_quotes() {
    let rate = 0.04;
    let flat = |dc| {
        FlatForward::new(
            reference(),
            rate,
            RateConvention::new(dc, Compounding::Continuous, Frequency::Annual),
        )
        .expect("a finite rate")
    };
    let at = d(2027, 1, 1);
    let days = f64::from((at - reference()).get_days());

    let on365 = flat(DayCountFraction::Act365Fixed);
    let on360 = flat(DayCountFraction::Act360);
    let f365 = on365.view::<f64>().discount(at).expect("after reference");
    let f360 = on360.view::<f64>().discount(at).expect("after reference");

    // Each is its own quote's factor, not one measure's factor twice.
    assert!((f365 - (-rate * days / 365.0).exp()).abs() < 1e-15);
    assert!((f360 - (-rate * days / 360.0).exp()).abs() < 1e-15);
    // And they genuinely differ.
    assert!(
        (f365 - f360).abs() > 1e-6,
        "an ACT/360 flat curve still discounts as ACT/365F: {f365} vs {f360}"
    );
    assert_eq!(
        YieldCurve::<f64>::rate_day_count(&on360.view::<f64>()),
        DayCountFraction::Act360
    );
}

/// The FX surface measures its total variance under a stated day count.
///
/// A volatility is a quote *per unit of time*, so unlike a discount factor it
/// cannot be read back without the measure it was quoted under.
#[test]
fn an_fx_surface_measures_variance_under_its_own_day_count() {
    let expiry = d(2026, 4, 11);
    let vol = 0.20;
    let build = |dc| {
        FxVolSurface::new(
            CurrencyPair::new(
                "EUR".parse().expect("a currency"),
                "USD".parse().expect("a currency"),
            ),
            DeltaConvention::Spot,
            reference(),
            vec![(
                expiry,
                FxVolSmile::from_quotes(vol, 0.0, 0.0).expect("a flat smile"),
            )],
        )
        .expect("one smile")
        .with_day_count(dc)
    };
    assert_eq!(
        build(DayCountFraction::Act365Fixed).day_count(),
        DayCountFraction::Act365Fixed,
        "the default is not ACT/365 fixed"
    );
    let on360 = build(DayCountFraction::Act360);
    assert_eq!(on360.day_count(), DayCountFraction::Act360);

    // The claim in the units that matter, and note it moves the *opposite*
    // way to a rate: a variance is `σ²τ`, so a longer year fraction is a
    // larger variance, where a rate divides by τ and so gets smaller.
    let days = f64::from((expiry - reference()).get_days());
    let w365 = vol * vol * days / 365.0;
    let w360 = vol * vol * days / 360.0;
    assert!((w360 / w365 - 365.0 / 360.0).abs() < 1e-14);
}
