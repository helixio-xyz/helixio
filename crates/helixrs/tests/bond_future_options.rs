//! Options on listed bond futures, off the quoted futures price and the
//! contract's option vol surface.
//!
//! A futures-style option is undiscounted Black-76
//! (Asay) and its American exercise adds nothing; a paid premium is discounted
//! to expiry and an American one is Barone-Adesi–Whaley; put–call parity holds
//! in both; a normal-vol American with a paid premium is refused; on or after
//! expiry the value is intrinsic; a missing quote or surface is refused by
//! name; diagnostics recombine to the model value; the option books beside a
//! bond and a future and reports rows on the futures-price and rate-vol axes,
//! each equal to a bump, first and second order.

use crate::common::{d, usd};
use std::sync::Arc;

use helixrs::marketdata::future_option_vol::FutureOptionVolSurface;
use helixrs::{
    AnyInstrument, BondFutureOption, BondFutureOptionError, Book, CollateralSpec, Curve,
    DayCountFraction, ExerciseStyle, ListedFutureId, MarketContext, MarketInputId, OptionKind,
    PiecewiseDiscount, PremiumStyle, Priceable, PricingError, PricingRiskFactors, RiskAxis, Trade,
    VolConvention,
};
use jiff::civil::Date;

const F: f64 = 111.25;

fn valuation() -> Date {
    d(2026, 10, 7)
}
fn expiry() -> Date {
    d(2027, 2, 19)
}
fn contract() -> ListedFutureId {
    "CBOT-ZN-2027-03".parse().expect("spelled")
}

fn lognormal() -> FutureOptionVolSurface {
    FutureOptionVolSurface::new(
        valuation(),
        vec![d(2026, 11, 20), d(2027, 2, 19), d(2027, 5, 21)],
        vec![106.0, 110.0, 114.0, 118.0],
        &[
            vec![0.066, 0.060, 0.058, 0.061],
            vec![0.068, 0.062, 0.060, 0.063],
            vec![0.070, 0.064, 0.062, 0.065],
        ],
        VolConvention::Lognormal,
    )
    .expect("a surface")
}

fn normal() -> FutureOptionVolSurface {
    FutureOptionVolSurface::flat(valuation(), 6.5, VolConvention::Normal).expect("a surface")
}

/// Discounting at a flat 4.5% continuously compounded.
fn market_at(rate: f64, surface: FutureOptionVolSurface) -> MarketContext {
    let dc = DayCountFraction::Act365Fixed;
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2027, 6, 1), d(2028, 1, 4)]
        .into_iter()
        .map(|date| (date, (-rate * dc.year_fraction(valuation(), date)).exp()))
        .collect();
    let discount = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    );
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(discount))
        .with_future_price(contract(), F)
        .expect("a price")
        .with_future_option_vols(contract(), surface)
}

fn market() -> MarketContext {
    market_at(0.045, lognormal())
}

fn option(
    strike: f64,
    kind: OptionKind,
    premium: PremiumStyle,
    exercise: ExerciseStyle,
) -> BondFutureOption {
    BondFutureOption::new(contract(), expiry(), strike, kind, premium, exercise, usd())
        .expect("well formed")
}

fn value(o: &BondFutureOption, m: &MarketContext) -> f64 {
    AnyInstrument::BondFutureOption(Box::new(o.clone()))
        .npv(m)
        .expect("a value")
}

/// Per 100 face for one contract at a point value of 1,000.
fn per_100(o: &BondFutureOption, m: &MarketContext) -> f64 {
    value(o, m) / 1_000.0
}

fn discount_to_expiry(m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let collateral = CollateralSpec::Currency(usd());
    let resolved = view
        .resolve(&helixrs::RiskFactors::discounted_by(&collateral))
        .expect("resolves");
    helixrs::YieldCurve::discount(&resolved.disc, expiry()).expect("a DF")
}

#[test]
fn undiscounted_put_call_parity_for_a_futures_style_option() {
    let m = market();
    for strike in [104.0, 111.25, 117.5] {
        for exercise in [ExerciseStyle::European, ExerciseStyle::American] {
            let call = option(
                strike,
                OptionKind::Call,
                PremiumStyle::FuturesStyle,
                exercise,
            );
            let put = option(
                strike,
                OptionKind::Put,
                PremiumStyle::FuturesStyle,
                exercise,
            );
            let parity = per_100(&call, &m) - per_100(&put, &m);
            assert!((parity - (F - strike)).abs() < 1e-12, "{strike}: {parity}");
        }
    }
}

#[test]
fn discounted_put_call_parity_for_a_paid_european() {
    let m = market();
    let df = discount_to_expiry(&m);
    for strike in [104.0, 111.25, 117.5] {
        let call = option(
            strike,
            OptionKind::Call,
            PremiumStyle::Paid,
            ExerciseStyle::European,
        );
        let put = option(
            strike,
            OptionKind::Put,
            PremiumStyle::Paid,
            ExerciseStyle::European,
        );
        let parity = per_100(&call, &m) - per_100(&put, &m);
        assert!(
            (parity - df * (F - strike)).abs() < 1e-12,
            "{strike}: {parity}"
        );
    }
}

#[test]
fn the_discount_curve_does_not_move_a_futures_style_option() {
    let call = option(
        110.0,
        OptionKind::Call,
        PremiumStyle::FuturesStyle,
        ExerciseStyle::American,
    );
    let at_low = value(&call, &market_at(0.01, lognormal()));
    let at_high = value(&call, &market_at(0.08, lognormal()));
    assert_eq!(at_low, at_high);
    let (_, risk) = Book::new()
        .with(Trade::new(
            "O",
            AnyInstrument::BondFutureOption(Box::new(call)),
            1.0,
        ))
        .risk_on(&market())
        .expect("risks");
    assert!(risk.on_axis(RiskAxis::Rate).is_empty());
    assert!(!risk.on_axis(RiskAxis::FuturePrice).is_empty());
}

#[test]
fn american_equals_european_for_a_futures_style_option() {
    let m = market();
    for kind in [OptionKind::Call, OptionKind::Put] {
        let european = option(
            117.0,
            kind,
            PremiumStyle::FuturesStyle,
            ExerciseStyle::European,
        );
        let american = option(
            117.0,
            kind,
            PremiumStyle::FuturesStyle,
            ExerciseStyle::American,
        );
        assert_eq!(value(&european, &m), value(&american, &m));
    }
}

#[test]
fn at_the_traded_premium_a_futures_style_option_is_worth_nothing() {
    let m = market();
    let call = option(
        112.0,
        OptionKind::Call,
        PremiumStyle::FuturesStyle,
        ExerciseStyle::American,
    );
    let model = per_100(&call, &m);
    let traded = call.clone().with_traded_premium(model).expect("a premium");
    assert!(value(&traded, &m).abs() < 1e-9);
    assert!(value(&traded.clone().with_position(helixrs::Position::Short), &m).abs() < 1e-9);
    let below = call.with_traded_premium(model - 0.1).expect("a premium");
    assert!(value(&below, &m) > 0.0);
    assert!(value(&below.with_position(helixrs::Position::Short), &m) < 0.0);
}

#[test]
fn a_paid_american_is_bounded_below_and_exercises_deep_in_the_money_early() {
    let m = market();
    let df = discount_to_expiry(&m);
    for strike in (100..=124).map(f64::from) {
        for kind in [OptionKind::Call, OptionKind::Put] {
            let european = per_100(
                &option(strike, kind, PremiumStyle::Paid, ExerciseStyle::European),
                &m,
            );
            let american = per_100(
                &option(strike, kind, PremiumStyle::Paid, ExerciseStyle::American),
                &m,
            );
            let intrinsic = ((F - strike) * kind.sign()).max(0.0);
            assert!(american >= european - 1e-12, "{kind:?} {strike}");
            assert!(american >= intrinsic - 1e-12, "{kind:?} {strike}");
            assert!(european <= df * (F * 2.0), "a sanity bound");
        }
    }
    let deep = option(
        124.0,
        OptionKind::Put,
        PremiumStyle::Paid,
        ExerciseStyle::American,
    );
    let shallow = option(
        124.0,
        OptionKind::Put,
        PremiumStyle::Paid,
        ExerciseStyle::European,
    );
    assert!(per_100(&deep, &m) > per_100(&shallow, &m) + 1e-4);
}

#[test]
fn at_a_non_positive_rate_a_paid_american_is_european() {
    for rate in [0.0, -0.005] {
        let m = market_at(rate, lognormal());
        let american = option(
            124.0,
            OptionKind::Put,
            PremiumStyle::Paid,
            ExerciseStyle::American,
        );
        let european = option(
            124.0,
            OptionKind::Put,
            PremiumStyle::Paid,
            ExerciseStyle::European,
        );
        assert_eq!(value(&american, &m), value(&european, &m), "{rate}");
    }
}

#[test]
fn a_normal_vol_american_with_a_paid_premium_is_refused() {
    let m = market_at(0.045, normal());
    let american = option(
        110.0,
        OptionKind::Call,
        PremiumStyle::Paid,
        ExerciseStyle::American,
    );
    let err = AnyInstrument::BondFutureOption(Box::new(american))
        .npv(&m)
        .expect_err("no Barone-Adesi-Whaley on a normal surface");
    let text = err.to_string();
    assert!(
        text.contains("American") && text.contains("normal"),
        "{text}"
    );
    // European and futures-style options price on the normal surface.
    for o in [
        option(
            110.0,
            OptionKind::Call,
            PremiumStyle::Paid,
            ExerciseStyle::European,
        ),
        option(
            110.0,
            OptionKind::Call,
            PremiumStyle::FuturesStyle,
            ExerciseStyle::American,
        ),
    ] {
        assert!(value(&o, &m) > 0.0);
    }
}

#[test]
fn on_or_after_expiry_the_value_is_intrinsic() {
    let m = MarketContext::new(expiry())
        .with_discount(
            CollateralSpec::Currency(usd()),
            Arc::new(Curve::Piecewise(
                PiecewiseDiscount::from_discount_factors(expiry(), &[(d(2028, 1, 4), 0.96)])
                    .expect("a curve"),
            )),
        )
        .with_future_price(contract(), F)
        .expect("a price")
        .with_future_option_vols(
            contract(),
            FutureOptionVolSurface::flat(expiry(), 0.06, VolConvention::Lognormal).expect("a vol"),
        );
    for premium in [PremiumStyle::Paid, PremiumStyle::FuturesStyle] {
        let put = option(115.0, OptionKind::Put, premium, ExerciseStyle::American);
        assert!((per_100(&put, &m) - 3.75).abs() < 1e-12);
        let call = option(115.0, OptionKind::Call, premium, ExerciseStyle::American);
        assert_eq!(per_100(&call, &m), 0.0);
    }
}

#[test]
fn a_zero_vol_option_is_its_discounted_intrinsic_value() {
    let m = market_at(
        0.045,
        FutureOptionVolSurface::flat(valuation(), 1e-12, VolConvention::Lognormal).expect("a vol"),
    );
    let df = discount_to_expiry(&m);
    let call = option(
        108.0,
        OptionKind::Call,
        PremiumStyle::Paid,
        ExerciseStyle::European,
    );
    assert!((per_100(&call, &m) - df * (F - 108.0)).abs() < 1e-10);
    let put = option(
        108.0,
        OptionKind::Put,
        PremiumStyle::FuturesStyle,
        ExerciseStyle::European,
    );
    assert!(per_100(&put, &m).abs() < 1e-10);
}

#[test]
fn a_missing_quote_or_surface_is_named() {
    let call = AnyInstrument::BondFutureOption(Box::new(option(
        110.0,
        OptionKind::Call,
        PremiumStyle::FuturesStyle,
        ExerciseStyle::European,
    )));
    // Every product declares a discount curve, so both markets hold one; a
    // futures-style option's value does not read it.
    let curve = || {
        Arc::new(Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(valuation(), &[(d(2028, 1, 4), 0.95)])
                .expect("a curve"),
        ))
    };
    let without_price = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), curve())
        .with_future_option_vols(
            contract(),
            FutureOptionVolSurface::flat(valuation(), 0.06, VolConvention::Lognormal)
                .expect("a vol"),
        );
    let err = call.npv(&without_price).expect_err("no price");
    assert!(
        matches!(&err, PricingError::MissingFuturePrice { contract: c } if *c == contract()),
        "{err:?}"
    );
    assert_eq!(
        err.missing_input(),
        Some(("future_price", "CBOT-ZN-2027-03".to_owned()))
    );
    let without_vols = MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(usd()), curve())
        .with_future_price(contract(), F)
        .expect("a price");
    let err = call.npv(&without_vols).expect_err("no vols");
    assert!(
        matches!(err, PricingError::MissingFutureOptionVols { .. }),
        "{err:?}"
    );
}

#[test]
fn construction_refuses_by_field() {
    let o = option(
        110.0,
        OptionKind::Call,
        PremiumStyle::Paid,
        ExerciseStyle::American,
    );
    assert!(matches!(
        o.clone().with_traded_premium(-0.1),
        Err(BondFutureOptionError::Premium(_))
    ));
    assert!(matches!(
        o.clone().with_contracts(0.0),
        Err(BondFutureOptionError::Contracts(_))
    ));
    assert!(matches!(
        o.with_contract_size(-1.0),
        Err(BondFutureOptionError::ContractSize(_))
    ));
    assert!(matches!(
        BondFutureOption::new(
            contract(),
            expiry(),
            f64::NAN,
            OptionKind::Call,
            PremiumStyle::Paid,
            ExerciseStyle::American,
            usd()
        ),
        Err(BondFutureOptionError::Strike(_))
    ));
}

#[test]
fn the_diagnostics_recombine_to_the_model_value() {
    let m = market();
    for (premium, exercise) in [
        (PremiumStyle::Paid, ExerciseStyle::American),
        (PremiumStyle::Paid, ExerciseStyle::European),
        (PremiumStyle::FuturesStyle, ExerciseStyle::American),
    ] {
        let put = option(122.0, OptionKind::Put, premium, exercise);
        let instrument = AnyInstrument::BondFutureOption(Box::new(put.clone()));
        let diag = helixrs::bond_future_option_diagnostics(&instrument, &m).expect("reads");
        assert_eq!(diag.futures_price, F);
        assert_eq!(diag.convention, VolConvention::Lognormal);
        assert!((diag.european + diag.early_exercise - per_100(&put, &m)).abs() < 1e-12);
        match (premium, exercise) {
            (PremiumStyle::Paid, ExerciseStyle::American) => {
                assert!(diag.early_exercise > 0.0 && diag.critical_price.is_some());
                assert!(diag.discount < 1.0);
            }
            (PremiumStyle::FuturesStyle, _) => {
                assert_eq!(diag.discount, 1.0);
                assert_eq!(diag.early_exercise, 0.0);
                assert!(diag.critical_price.is_none());
            }
            _ => assert_eq!(diag.early_exercise, 0.0),
        }
    }
}

#[test]
fn the_option_books_beside_a_bond_and_a_future_and_reports_its_axes() {
    use helixrs::{BondFuturePosition, CallableBond, Deliverable, FixedRateBond, Frequency};
    let m = market();
    let note = |coupon: f64| {
        FixedRateBond::bullet(
            usd(),
            d(2025, 2, 15),
            d(2034, 2, 15),
            coupon,
            Frequency::SemiAnnual,
            DayCountFraction::ActActIcma,
            100.0,
        )
        .expect("a bond")
    };
    let bond = AnyInstrument::Callable(Box::new(CallableBond::new(note(0.0425), Vec::new())));
    let future =
        AnyInstrument::BondFuturePosition(Box::new(BondFuturePosition::from_deliverables(
            d(2027, 3, 31),
            vec![Deliverable {
                key: "US0000000007".to_owned(),
                bond: note(0.0425),
                conversion_factor: 0.8512,
                repo_group: None,
            }],
            10.0,
            100_000.0,
            110.0,
        )));
    let paid = AnyInstrument::BondFutureOption(Box::new(option(
        116.0,
        OptionKind::Put,
        PremiumStyle::Paid,
        ExerciseStyle::American,
    )));
    let axes = paid.axes().expect("axes");
    assert!(axes.contains(RiskAxis::FuturePrice) && axes.contains(RiskAxis::RateVol));
    let book = Book::new()
        .with(Trade::new("B", bond, 1_000_000.0))
        .with(Trade::new("F", future, 1.0))
        .with(Trade::new("P", paid, 10.0));
    let (value, risk) = book.risk_on(&m).expect("every trade values and risks");
    assert!(value.is_finite());
    let on_price = risk.on_axis(RiskAxis::FuturePrice);
    assert_eq!(on_price.len(), 1, "only the option reads the quoted price");
    assert!(on_price[0].value < 0.0, "a put loses as the future rises");
    assert!(!risk.on_axis(RiskAxis::RateVol).is_empty());
    assert!(!risk.on_axis(RiskAxis::Rate).is_empty());
}

/// Every lifted input the option reads: its AD row (first order, `SecondOrderForward` seeded
/// on that input, second order on the futures price) agrees with a central
/// difference.
#[test]
fn delta_gamma_and_vega_agree_with_bumps() {
    let m = market();
    for o in [
        option(
            116.0,
            OptionKind::Put,
            PremiumStyle::Paid,
            ExerciseStyle::American,
        ),
        option(
            110.5,
            OptionKind::Call,
            PremiumStyle::FuturesStyle,
            ExerciseStyle::American,
        ),
    ] {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        let ids = view.input_ids();
        let at = |i: usize, x: f64| {
            let mut lifted = m.lift::<f64>();
            lifted.parameters_mut()[i] += x;
            let view = m.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&o.risk_factors().expect("declares"))
                .expect("resolves");
            o.npv(&resolved).expect("a value")
        };
        let mut checked = 0;
        for (i, id) in ids.iter().enumerate() {
            let forward_value = {
                let lifted = m
                    .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(i)
                    .expect("its own length");
                let view = m.view(&lifted).expect("layout");
                let resolved = view
                    .resolve(&o.risk_factors().expect("declares"))
                    .expect("resolves");
                o.npv(&resolved).expect("a value")
            };
            let h = match id {
                MarketInputId::FuturePrice { .. } => 1e-3,
                _ => 1e-6,
            };
            let fd = (at(i, h) - at(i, -h)) / (2.0 * h);
            let ad = forward_value.first_derivative();
            assert!(
                (ad - fd).abs() <= 1e-6 * fd.abs().max(1.0),
                "{id}: AD {ad} vs bump {fd}"
            );
            if let MarketInputId::FuturePrice { .. } = id {
                let fd2 = (at(i, h) - 2.0 * at(i, 0.0) + at(i, -h)) / (h * h);
                let ad2 = forward_value.second_derivative();
                assert!(
                    (ad2 - fd2).abs() <= 1e-5 * fd2.abs().max(1.0),
                    "gamma: AD {ad2} vs bump {fd2}"
                );
            }
            if fd.abs() > 1e-6 {
                checked += 1;
            }
        }
        // The quote, at least one vol node, and for the paid option the curve.
        assert!(checked >= 2, "{checked} inputs moved");
    }
}

#[test]
fn a_template_drafts_the_month_with_its_venue_terms() {
    // January 2027's rule Friday is Christmas 2026 and April 2027's Good
    // Friday: CBOT lists the business day before (TNF27 24 Dec 2026, TNJ27
    // 25 Mar 2027), and the Christmas Friday's weekly would end the same day.
    let cbot =
        helixrs::bond_future_option_from_template("CBOT-OZN", 2027, 1, 112.5, OptionKind::Call)
            .expect("a January option");
    assert_eq!(cbot.expiry, d(2026, 12, 24));
    assert_eq!(
        helixrs::bond_future_option_from_template("CBOT-OTN", 2027, 4, 112.5, OptionKind::Call)
            .expect("an April option")
            .expiry,
        d(2027, 3, 25)
    );
    let err = helixrs::weekly_bond_future_option_from_template(
        "CBOT-OZN",
        d(2026, 12, 25),
        112.5,
        OptionKind::Call,
    )
    .expect_err("the serial's day");
    assert!(err.to_string().contains("serial"), "{err}");
    // ICE states no roll: April 2027's Good Friday is refused, the expiry is
    // the caller's.
    let err =
        helixrs::bond_future_option_from_template("ICE-R-OPT", 2027, 4, 95.0, OptionKind::Call)
            .expect_err("a holiday Friday");
    assert!(err.to_string().contains("2027-03-26"), "{err}");
    let feb =
        helixrs::bond_future_option_from_template("CBOT-OZN", 2027, 2, 112.5, OptionKind::Call)
            .expect("a February option");
    assert_eq!(feb.contract.to_string(), "CBOT-ZN-2027-03");
    assert_eq!(feb.expiry, d(2027, 1, 22));
    assert_eq!(feb.premium_style, PremiumStyle::Paid);
    assert_eq!(feb.exercise, ExerciseStyle::American);
    assert_eq!(feb.contract_size, 100_000.0);
    let two_year =
        helixrs::bond_future_option_from_template("cbot-ozt", 2027, 3, 104.0, OptionKind::Put)
            .expect("a 2-year option");
    assert_eq!(two_year.contract_size, 200_000.0);
    let bund =
        helixrs::bond_future_option_from_template("EUREX-OGBL", 2026, 11, 128.0, OptionKind::Put)
            .expect("a Bund option");
    assert_eq!(bund.contract.to_string(), "EUREX-FGBL-2026-12");
    assert_eq!(bund.expiry, d(2026, 10, 23));
    assert_eq!(bund.premium_style, PremiumStyle::FuturesStyle);
    // April 2027's rule Friday is Good Friday: Eurex states the roll to the
    // exchange day before, and the weekly that Friday would end the same day.
    let april =
        helixrs::bond_future_option_from_template("EUREX-OGBL", 2027, 4, 128.0, OptionKind::Put)
            .expect("an April option");
    assert_eq!(april.expiry, d(2027, 3, 25));
    let err = helixrs::weekly_bond_future_option_from_template(
        "EUREX-OGBL",
        d(2027, 3, 26),
        128.0,
        OptionKind::Put,
    )
    .expect_err("the monthly's day");
    assert!(err.to_string().contains("monthly"), "{err}");
    assert_eq!(bund.currency.code(), "EUR");
    // A code of another family, and an unknown code, are refused by name.
    for code in ["USD-SOFR-OIS", "NOPE"] {
        let err = helixrs::bond_future_option_from_template(code, 2027, 2, 100.0, OptionKind::Call)
            .expect_err("not a futures option template");
        assert!(err.to_string().contains(code), "{err}");
    }
}

#[test]
fn a_price_shock_moves_the_option_by_its_delta() {
    use helixrs::{Scenario, Selector, Shift, ShiftType};
    let m = market();
    let put = AnyInstrument::BondFutureOption(Box::new(option(
        116.0,
        OptionKind::Put,
        PremiumStyle::Paid,
        ExerciseStyle::American,
    )));
    let (base, risk) = Book::new()
        .with(Trade::new("P", put.clone(), 1.0))
        .risk_on(&m)
        .expect("risks");
    let delta = risk.on_axis(RiskAxis::FuturePrice)[0].value;
    let selector: Selector = "future_price(CBOT-ZN-2027-03)".parse().expect("a selector");
    assert_eq!(selector.to_string(), "future_price(CBOT-ZN-2027-03)");
    let bumped = m
        .under(&Scenario::new("up").with(selector.clone(), Shift::Parallel(0.01)))
        .expect("applies");
    assert_eq!(bumped.future_price(&contract()), Some(F + 0.01));
    let pnl = put.npv(&bumped).expect("a value") - base;
    assert!(
        (pnl - delta * 0.01).abs() < 1e-3 * (delta * 0.01).abs(),
        "{pnl} vs {}",
        delta * 0.01
    );
    // Relative, and the whole axis.
    let relative = m
        .under(&Scenario::new("rel").with_shift_type(
            selector.clone(),
            Shift::Parallel(0.01),
            ShiftType::Relative,
        ))
        .expect("applies");
    assert!((relative.future_price(&contract()).unwrap() - F * 1.01).abs() < 1e-12);
    let axis = m
        .under(
            &Scenario::new("axis")
                .with(Selector::Axis(RiskAxis::FuturePrice), Shift::Parallel(-0.5)),
        )
        .expect("applies");
    assert_eq!(axis.future_price(&contract()), Some(F - 0.5));
    // A price taken to zero is refused.
    assert!(
        m.under(&Scenario::new("crash").with(selector, Shift::Parallel(-F)))
            .is_err()
    );
}

#[test]
fn a_vol_shock_moves_the_contract_surface_and_an_unquoted_contract_is_refused() {
    use helixrs::{Scenario, Selector, Shift};
    let m = market();
    let selector: Selector = "future_option_vol(CBOT-ZN-2027-03)"
        .parse()
        .expect("a selector");
    let up = m
        .under(&Scenario::new("vol").with(selector, Shift::Parallel(0.10)))
        .expect("applies");
    assert_eq!(
        up.future_option_vols(&contract()).expect("held"),
        &lognormal().scaled(1.1)
    );
    let unquoted: Selector = "future_price(EUREX-FGBL-2026-12)"
        .parse()
        .expect("a selector");
    let err = m
        .under(&Scenario::new("x").with(unquoted, Shift::Parallel(0.1)))
        .expect_err("not quoted");
    assert!(err.to_string().contains("EUREX-FGBL-2026-12"), "{err}");
    // A malformed contract is refused by the identity's own reason.
    let err = "future_price(CBOT-ZN-2027-13)"
        .parse::<Selector>()
        .expect_err("a month");
    assert!(err.to_string().contains("month"), "{err}");
}
