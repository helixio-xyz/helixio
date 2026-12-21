//! Synthetic single-name fixtures. Money tolerance is 1e-6 on a million.
use helixrs::{statics::templates::credit::cds_standard, *};
use jiff::{Span, civil::Date};
use std::sync::Arc;
type Config = IsdaCdsConfig;
const T: Date = Date::constant(2026, 5, 21);
const N: f64 = 1e6;
const DC: DayCountFraction = DayCountFraction::Act365Fixed;
fn date(i: i64) -> Date {
    T + Span::new().days(i)
}
fn trade() -> CreditDefaultSwap {
    CreditDefaultSwap::standard(&cds_standard(), T, "TEST", "USD".parse().unwrap(), 1, N)
        .with_coupon(0.01)
        .build()
        .expect("a standard contract")
}
fn market(d: Curve, h: Survival) -> MarketContext {
    MarketContext::new(T)
        .with_discount(helixrs::Currency::USD, Arc::new(d))
        .with_credit_curve(
            "TEST/SeniorUnSec/XR14/USD".parse().unwrap(),
            Arc::new(h),
            Some(0.4),
        )
}
fn flat(r: f64, h: f64) -> MarketContext {
    market(
        Curve::flat(T, r, DC).unwrap(),
        Survival::FlatHazard(FlatHazard::new(T, h, DC).unwrap()),
    )
}
fn diag(i: &AnyInstrument, m: &MarketContext) -> CdsDiagnostics {
    let Diagnostics::Cds(d) = i.diagnostics(m).unwrap() else {
        panic!("expected CDS")
    };
    d
}
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} vs {b}");
}
#[test]
fn isolation() {
    let m = flat(0.03, 0.02);
    let original = AnyInstrument::Cds(trade());
    let a = trade().with_cds_config(Config::default());
    let b = trade().with_cds_config(Config::no_bias_flat());
    let first = diag(&a, &m);
    assert_eq!(first, diag(&original, &m));
    assert_eq!(
        b.diagnostics_with_config(&m).unwrap().1,
        Some(Config::no_bias_flat())
    );
    assert_ne!(first.accrual, diag(&b, &m).accrual);
    assert_eq!(first, diag(&a, &m));
    assert_eq!(a.npv(&m).unwrap(), original.npv(&m).unwrap());
}
#[test]
fn boundaries() {
    let m = flat(0.03, 0.02);
    let include = Config {
        settlement_date_flows: SettlementDateFlows::Include,
        ..Config::default()
    };
    for buyer in [true, false] {
        let c =
            CreditDefaultSwap::standard(&cds_standard(), T, "TEST", "USD".parse().unwrap(), 1, N)
                .with_coupon(0.01)
                .with_side(if buyer {
                    helixrs::ProtectionSide::Buyer
                } else {
                    helixrs::ProtectionSide::Seller
                })
                .build()
                .expect("a standard contract")
                .with_upfront(0.02);
        for offset in [-1, 0, 1] {
            let mut t = c.clone();
            t.cash_settlement = Some(date(offset));
            let a = t.clone().with_cds_config(Config::default());
            let b = t.with_cds_config(include);
            let (x, y) = (diag(&a, &m), diag(&b, &m));
            assert_eq!(x.cds_config, Config::default());
            assert_eq!(y.cds_config, include);
            if offset == 0 {
                assert_eq!((x.upfront, x.rebate), (0., 0.));
                close(y.upfront.abs(), 20000.);
                assert!(y.rebate * y.upfront < 0.);
                close(
                    b.npv(&m).unwrap() - a.npv(&m).unwrap(),
                    y.upfront + y.rebate,
                );
            } else {
                // Away from settlement only the reported conventions differ.
                assert_eq!(
                    y,
                    CdsDiagnostics {
                        cds_config: include,
                        ..x
                    }
                );
            }
            let mut t = c.clone();
            t.effective = t.premium.coupons()[0].payment_date() + Span::new().days(offset);
            let a = t.clone().with_cds_config(Config::default());
            let b = t.with_cds_config(include);
            let (x, y) = (diag(&a, &m), diag(&b, &m));
            assert_eq!(x.cds_config, Config::default());
            assert_eq!(y.cds_config, include);
            if offset == 0 {
                assert_ne!(x.premium, y.premium);
                close(
                    b.npv(&m).unwrap() - a.npv(&m).unwrap(),
                    y.premium - x.premium,
                );
                close(b.par_spread(&m).unwrap(), y.protection.abs() / y.annuity);
            } else {
                // Away from settlement only the reported conventions differ.
                assert_eq!(
                    y,
                    CdsDiagnostics {
                        cds_config: include,
                        ..x
                    }
                );
            }
        }
    }
}
#[test]
fn signed_thresholds() {
    for x in [-0.0001, 0., 1e-9, 0.00009999, 0.00010001] {
        let h = 0.02;
        let m = flat(x - h, h);
        let t = trade();
        let years = DC.year_fraction(T, t.maturity());
        let expected = if x == 0. {
            years
        } else {
            -(-x * years).exp_m1() / x
        };
        for numerical_fix in [NumericalFix::Taylor, NumericalFix::Automatic] {
            let d = diag(
                &t.clone().with_cds_config(Config {
                    numerical_fix,
                    ..Config::default()
                }),
                &m,
            );
            close(d.protection, N * 0.6 * h * expected);
            assert!(d.accrual.is_finite());
        }
    }
}
// Independent four-point Gauss integration on piecewise exponential curves.
// The first (already accruing) coupon contains discount and credit breaks
// 9 and 17 days after valuation. Rates in decimal units, time in actual days.
fn discount(t: f64) -> f64 {
    (-(0.01 * t.min(9.) + 0.06 * (t - 9.).max(0.)) / 365.).exp()
}
fn survival(t: f64) -> f64 {
    (-(0.08 * t.min(17.) + 0.02 * (t - 17.).max(0.)) / 365.).exp()
}
fn days(d: Date) -> f64 {
    f64::from((d - T).get_days())
}
fn integral(a: f64, b: f64, f: impl Fn(f64) -> f64) -> f64 {
    let mut sum = 0.;
    for (x, w) in [
        (0.3399810435848563, 0.6521451548625461),
        (0.8611363115940526, 0.3478548451374538),
    ] {
        let mid = a.midpoint(b);
        let half = (b - a) / 2.;
        sum += half * w * (f(mid - half * x) + f(mid + half * x));
    }
    sum
}
fn shaped() -> MarketContext {
    let disc = PiecewiseDiscount::from_discount_factors(
        T,
        &[(date(9), discount(9.)), (date(800), discount(800.))],
    )
    .unwrap();
    let credit =
        helixrs::curves::survival::IsdaSurvival::new(T, &[(date(17), 0.08), (date(800), 0.02)], DC)
            .unwrap();
    market(Curve::Piecewise(disc), Survival::Isda(credit))
}
#[test]
fn all_conventions() {
    let m = shaped();
    let mut c = trade().with_upfront(0.01);
    c.cash_settlement = Some(T);
    let protection = [0., 9., 17., days(c.maturity())]
        .windows(2)
        .map(|s| {
            integral(s[0], s[1], |t| {
                discount(t) * survival(t) * if t < 17. { 0.08 } else { 0.02 } / 365.
            })
        })
        .sum::<f64>()
        * N
        * 0.6;
    for accrual_bias in [AccrualBias::HalfDay, AccrualBias::None] {
        for forwards_in_coupon_period in [
            ForwardsInCouponPeriod::Flat,
            ForwardsInCouponPeriod::Piecewise,
        ] {
            let mut accrued = 0.;
            let mut premium = 0.;
            for cp in c.premium.coupons() {
                let origin = days(cp.accrual_start().unwrap()) - 1.;
                let left = origin.max(0.);
                let end = days(cp.payment_date()) - 1.;
                premium += cp.year_fraction() * discount(end + 1.) * survival(end);
                let mut grid = vec![left];
                if forwards_in_coupon_period == ForwardsInCouponPeriod::Piecewise {
                    grid.extend([9., 17.].into_iter().filter(|t| *t > left && *t < end));
                }
                grid.push(end);
                for pair in grid.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    let h = (survival(a) / survival(b)).ln() / (b - a);
                    accrued += integral(a, b, |t| {
                        let u = (t - a) / (b - a);
                        let weight = (discount(a) * survival(a)).powf(1. - u)
                            * (discount(b) * survival(b)).powf(u);
                        let adjustment = if accrual_bias == AccrualBias::HalfDay {
                            0.5
                        } else {
                            0.
                        };
                        weight * h * (t - origin + adjustment) / 360.
                    });
                }
            }
            for numerical_fix in [
                NumericalFix::Automatic,
                NumericalFix::Taylor,
                NumericalFix::None,
            ] {
                for settlement_date_flows in
                    [SettlementDateFlows::Include, SettlementDateFlows::Exclude]
                {
                    let cfg = Config {
                        accrual_bias,
                        forwards_in_coupon_period,
                        numerical_fix,
                        settlement_date_flows,
                    };
                    let i = c.clone().with_cds_config(cfg);
                    let d = diag(&i, &m);
                    close(d.accrual, -N * 0.01 * accrued);
                    close(d.protection, protection);
                    close(d.premium, -N * 0.01 * premium);
                    let paid = if settlement_date_flows == SettlementDateFlows::Include {
                        1.
                    } else {
                        0.
                    };
                    close(d.upfront, -N * 0.01 * paid);
                    close(d.rebate, paid * 0.01 * c.accrued_to_effective());
                    close(
                        i.npv(&m).unwrap(),
                        d.protection + d.accrual + d.premium + d.rebate + d.upfront,
                    );
                }
            }
        }
    }
}
#[test]
fn unaffected_modes() {
    for mode in [
        AccrualOnDefault::Halfway,
        AccrualOnDefault::None,
        AccrualOnDefault::Proportional,
    ] {
        let mut c = trade();
        c.accrual_on_default = mode;
        let m = if mode == AccrualOnDefault::Proportional {
            flat(0.03, 0.02)
        } else {
            shaped()
        };
        let a = diag(&AnyInstrument::Cds(c.clone()), &m);
        let b = diag(
            &c.with_cds_config(Config {
                forwards_in_coupon_period: ForwardsInCouponPeriod::Flat,
                accrual_bias: if mode == AccrualOnDefault::Proportional {
                    AccrualBias::HalfDay
                } else {
                    AccrualBias::None
                },
                ..Config::default()
            }),
            &m,
        );
        close(a.accrual, b.accrual);
        assert_eq!(a.protection, b.protection);
    }
    let mut c = trade();
    c.upfront = f64::INFINITY;
    assert!(c.with_cds_config(Config::default()).npv(&shaped()).is_err());
}

fn ladder() -> Vec<CalibrationInstrument> {
    let mut t = trade();
    t.notional = N;
    let mut long =
        CreditDefaultSwap::standard(&cds_standard(), T, "TEST", "USD".parse().unwrap(), 3, N)
            .with_coupon(0.01)
            .build()
            .expect("a standard contract");
    long.cash_settlement = Some(date(5));
    vec![
        CalibrationInstrument::par(t.maturity(), AnyInstrument::Cds(t), 0.01),
        CalibrationInstrument::upfront(long.maturity(), AnyInstrument::Cds(long), 0.009),
    ]
}
fn fit(calibration_instruments: &[CalibrationInstrument], recovery: f64) -> CalibratedSurvival {
    calibrate_survival_on(
        &helixrs::MarketContext::new(T),
        calibration_instruments,
        &Curve::flat(T, 0.03, DC).unwrap(),
        Some(recovery),
        DC,
        &helixrs::CalibrationOptions::default(),
    )
    .unwrap()
}
#[test]
fn mixed_ladders() {
    let cfg = Config::no_bias_flat();
    let calibration_instruments = cfg.configure_calibration_instruments(&ladder()).unwrap();
    let disc = Curve::flat(T, 0.03, DC).unwrap();
    let h = fit(&calibration_instruments, 0.4);
    let d = calibrate_survival_density_on(
        &helixrs::MarketContext::new(T),
        &calibration_instruments,
        &disc,
        Some(0.4),
        DC,
        &helixrs::CalibrationOptions::default(),
    )
    .unwrap();
    assert_eq!(h.cds_config(), Some(cfg));
    assert_eq!(d.cds_config(), Some(cfg));
    for curve in [Survival::Isda(h.curve), Survival::Density(d.curve)] {
        let m = market(disc.clone(), curve);
        close(calibration_instruments[0].instrument.npv(&m).unwrap(), 0.);
        close(
            calibration_instruments[1].instrument.npv(&m).unwrap(),
            0.009 * N * (-0.03_f64 * 5. / 365.).exp(),
        );
    }
}

#[test]
fn each_credit_solve_uses_its_own_grid_and_discount_factors() {
    let mut calibration_instruments = ladder();
    // Quote settlement can differ from the trade's cash settlement on day 5.
    calibration_instruments[1] = CalibrationInstrument::priced_for_settlement(
        calibration_instruments[1].pillar,
        (*calibration_instruments[1].instrument).clone(),
        0.009,
        N,
        date(7),
    );
    let solve = |knot: i32, first_df: f64| {
        let disc = Curve::Piecewise(
            PiecewiseDiscount::from_discount_factors(
                T,
                &[(date(i64::from(knot)), first_df), (date(1400), 0.88)],
            )
            .unwrap(),
        );
        let fit = calibrate_survival_on(
            &helixrs::MarketContext::new(T),
            &calibration_instruments,
            &disc,
            Some(0.4),
            DC,
            &helixrs::CalibrationOptions::default(),
        )
        .unwrap();
        let m = market(disc, Survival::Isda(fit.curve.clone()));
        close(calibration_instruments[0].instrument.npv(&m).unwrap(), 0.);
        close(
            calibration_instruments[1].instrument.npv(&m).unwrap(),
            0.009 * N * first_df.powf(7. / f64::from(knot)),
        );
        fit.curve
    };
    let first = solve(31, 0.997);
    assert_ne!(first, solve(31, 0.994));
    assert_ne!(first, solve(59, 0.997));
    assert_eq!(first, solve(31, 0.997));
}

#[cfg(feature = "serde")]
#[test]
fn persisted_refit() {
    for calibration_instruments in [
        ladder(),
        Config::no_bias_flat()
            .configure_calibration_instruments(&ladder())
            .unwrap(),
    ] {
        let original = fit(&calibration_instruments, 0.4);
        let key = trade().credit;
        let registered = MarketContext::new(T).with_credit_curve(key.clone(), original, Some(0.4));
        let data = postcard::to_stdvec(&**registered.survival_refit(&key).unwrap()).unwrap();
        let recipe: helixrs::calibration::SurvivalRefit = postcard::from_bytes(&data).unwrap();
        assert_eq!(
            recipe.cds_config(),
            calibration_instruments[0].instrument.cds_config()
        );
        let solved = recipe
            .solve(Some(0.42), &FixingStore::new(), &FxRates::new())
            .unwrap();
        let fresh = fit(&calibration_instruments, 0.42);
        assert_eq!(**solved.curve(), Survival::Isda(fresh.curve));
    }
}

#[test]
fn sensitivities() {
    let calibration_instruments = Config::no_bias_flat()
        .configure_calibration_instruments(&ladder())
        .unwrap();
    let fit0 = fit(&calibration_instruments, 0.4);
    let jac = fit0.provenance.ladder().unwrap().jacobian();
    let instrument =
        CreditDefaultSwap::standard(&cds_standard(), T, "TEST", "USD".parse().unwrap(), 2, N)
            .with_coupon(0.01)
            .build()
            .expect("a standard contract")
            .with_cds_config(Config::half_day_flat());
    let at = |rate: f64, recovery, curve| {
        MarketContext::new(T)
            .with_discount(
                helixrs::Currency::USD,
                Arc::new(Curve::Piecewise(
                    PiecewiseDiscount::from_discount_factors(T, &[(date(365), (-rate).exp())])
                        .unwrap(),
                )),
            )
            .with_credit_curve(trade().credit, Survival::Isda(curve), Some(recovery))
    };
    let base = at(0.03, 0.4, fit0.curve.clone());
    let (_, risk) = risk_with(&base, &mut helixrs::qad::Tape::empty(), |v| {
        v.npv(&instrument)
    })
    .unwrap();
    let check = |actual: f64, expected: f64| {
        assert!(
            (actual - expected).abs() < 2e-6 * expected.abs().max(1.),
            "{actual} vs {expected}"
        );
    };
    let h = 1e-6;
    let pv = |r, recovery, curve| instrument.npv(&at(r, recovery, curve)).unwrap();
    for axis in [RiskAxis::Recovery, RiskAxis::Rate] {
        let bump = |b| {
            if axis == RiskAxis::Rate {
                pv(0.03 - b, 0.4, fit0.curve.clone())
            } else {
                pv(0.03, 0.4 + b, fit0.curve.clone())
            }
        };
        check(risk.total_on(axis), (bump(h) - bump(-h)) / (2. * h));
    }
    let credit = risk.on_axis(RiskAxis::Credit);
    assert_eq!(credit.len(), 2);
    for j in 0..2 {
        let solve = |shift| {
            let mut quotes = fit0.refit.quotes();
            quotes[j] += shift;
            fit(
                &fit0
                    .refit
                    .requoted(&quotes)
                    .unwrap()
                    .calibration_instruments,
                0.4,
            )
            .curve
        };
        let (plus, minus) = (solve(h), solve(-h));
        for (i, row) in jac.iter().enumerate() {
            check(
                row[j],
                (plus.parameters()[i] - minus.parameters()[i]) / (2. * h),
            );
        }
        check(
            credit
                .iter()
                .zip(jac)
                .map(|(e, row)| e.value * row[j])
                .sum(),
            (pv(0.03, 0.4, plus) - pv(0.03, 0.4, minus)) / (2. * h),
        );
    }
}

#[test]
fn valuation_settings_do_not_allocate_per_coupon() {
    use crate::common::alloc::allocations_during;
    let m = flat(0.03, 0.02);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).unwrap();
    let mut counts = Vec::new();
    for years in [1, 10] {
        let c = CreditDefaultSwap::standard(
            &cds_standard(),
            T,
            "TEST",
            "USD".parse().unwrap(),
            years,
            N,
        )
        .with_coupon(0.01)
        .build()
        .expect("a standard contract");
        for i in [
            AnyInstrument::Cds(c.clone()),
            c.clone().with_cds_config(Config::default()),
            c.with_cds_config(Config::no_bias_flat()),
        ] {
            let resolved = view.resolve(&i.risk_factors().unwrap()).unwrap();
            let value = || Priceable::npv(&i, &resolved).unwrap();
            let _ = value();
            let (_, count) = allocations_during(value);
            counts.push(count);
        }
    }
    assert!(counts.iter().all(|n| *n == counts[0]), "{counts:?}");
}

#[test]
fn extra_credit_newton_steps_do_not_allocate() {
    use crate::common::alloc::allocations_during;
    let mut counts = Vec::new();
    let mut iterations = Vec::new();
    let disc = Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(
            T,
            &[(date(9), discount(9.)), (date(800), discount(800.))],
        )
        .unwrap(),
    );
    for upfront in [0.009, 0.15] {
        let mut calibration_instruments = ladder();
        calibration_instruments[1] = calibration_instruments[1].requoted(upfront).unwrap();
        let solve = || {
            calibrate_survival_on(
                &helixrs::MarketContext::new(T),
                &calibration_instruments,
                &disc,
                Some(0.4),
                DC,
                &helixrs::CalibrationOptions::default(),
            )
            .unwrap()
        };
        let _ = solve();
        let (result, count) = allocations_during(solve);
        iterations.push(result.solves.iter().map(|s| s.iterations).sum::<usize>());
        counts.push(count);
    }
    assert_ne!(iterations[0], iterations[1]);
    assert_eq!(counts[0], counts[1]);
}

/// The CDS builder: built as it stands it is the standard contract —
/// protection bought at the template's coupon, accrual on default
/// proportional — and each `with_` clause changes one term.
#[test]
fn the_cds_builder_defaults_to_the_standard_contract() {
    let template = cds_standard();
    let usd: Currency = Currency::USD;
    let standard = CreditDefaultSwap::standard(&template, T, "TEST", usd, 5, N)
        .build()
        .expect("a standard contract");
    assert_eq!(standard.accrual_on_default, AccrualOnDefault::Proportional);
    assert_eq!(standard.premium.direction(), Direction::Pay);
    let stated = CreditDefaultSwap::standard(&template, T, "TEST", usd, 5, N)
        .with_coupon(template.standard_coupon)
        .with_side(ProtectionSide::Buyer)
        .with_accrual_on_default(AccrualOnDefault::Proportional)
        .build()
        .expect("a standard contract");
    assert_eq!(standard, stated);

    let sold = CreditDefaultSwap::standard(&template, T, "TEST", usd, 5, N)
        .with_side(ProtectionSide::Seller)
        .with_accrual_on_default(AccrualOnDefault::None)
        .build()
        .expect("a standard contract");
    assert_eq!(sold.premium.direction(), Direction::Receive);
    assert_eq!(sold.accrual_on_default, AccrualOnDefault::None);
    assert_eq!(
        standard
            .clone()
            .with_accrual_on_default(AccrualOnDefault::None)
            .accrual_on_default,
        AccrualOnDefault::None
    );

    // A tenor in years and its own maturity state one contract, as do an
    // entity's name and the identity the template gives it.
    let by_maturity = CreditDefaultSwap::standard(
        &template,
        T,
        standard.credit.clone(),
        usd,
        standard.maturity(),
        N,
    )
    .build()
    .expect("a standard contract");
    assert_eq!(standard, by_maturity);
}

/// A maturity the protection cannot reach is refused with its cause, not
/// panicked on.
#[test]
fn the_cds_builder_refuses_a_maturity_before_protection_starts() {
    use std::error::Error as _;
    let refused =
        CreditDefaultSwap::standard(&cds_standard(), T, "TEST", Currency::USD, date(-30), N)
            .build()
            .unwrap_err();
    assert!(matches!(refused, CreditError::Schedule(_)), "{refused}");
    assert!(refused.source().is_some());
    assert!(
        refused.to_string().contains("premium schedule"),
        "{refused}"
    );
}
