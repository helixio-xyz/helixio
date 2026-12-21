//! A fixed repo paying interest on a schedule: each interim date pays the
//! period's interest on the cash, the far amount only the last period's —
//! the cash leg verified by hand.

use crate::common::{d, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::curves::spread::RepoSpread;
use helixrs::instruments::repo::{CouponTreatment, Repo, RepoError, RepoRate, RepoSide, RepoTerms};
use helixrs::market::frame::Column;
use helixrs::statics::securities::PriceBasis;
use helixrs::{
    AnyInstrument, CollateralSpec, Curve, CurveId, DayCountFraction, FixedRateBond, Frequency,
    MarketContext, PiecewiseDiscount, Priceable, PricingRiskFactors, PricingView, YieldCurve,
};

fn as_of() -> Date {
    d(2026, 7, 1)
}

fn flat(z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 7, 1), d(2038, 7, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(as_of(), date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(as_of(), &pillars).expect("flat"))
}

const SOFR: &str = "USD-SOFR";

fn floating(spread: f64) -> RepoRate {
    RepoRate::Floating {
        index: SOFR.to_owned(),
        spread,
    }
}

fn market() -> MarketContext {
    MarketContext::new(as_of())
        .with_discount(CollateralSpec::Currency(usd()), Arc::new(flat(0.042)))
        .with_projection(SOFR, Arc::new(flat(0.041)))
        .with_repo_spread(
            "USD",
            Arc::new(Curve::RepoSpread(
                RepoSpread::new(
                    as_of(),
                    &[(d(2026, 8, 1), 0.0003), (d(2026, 10, 1), 0.0005)],
                    DayCountFraction::Act360,
                )
                .expect("spread"),
            )),
            CurveId::Discount(CollateralSpec::Currency(usd())),
        )
}

fn bond() -> FixedRateBond {
    FixedRateBond::bullet(
        usd(),
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed")
}

fn repo(rate: RepoRate) -> Repo {
    Repo::new(
        RepoTerms {
            side: RepoSide::ReverseRepo,
            currency: usd(),
            start: d(2026, 7, 2),
            end: d(2026, 9, 30),
            rate,
            day_count: DayCountFraction::Act360,
            margin_ratio: 1.0,
            margin_basis: PriceBasis::Dirty,
        },
        bond(),
        helixrs::RepoAmount::Nominal(10_000_000.0),
        100.0,
    )
    .expect("well formed")
}

fn with_view<T>(repo: &Repo, f: impl FnOnce(&PricingView<'_, f64>) -> T) -> T {
    let m = market();
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&repo.risk_factors().expect("declares"))
        .expect("resolves");
    f(&resolved)
}

fn npv(repo: &Repo) -> f64 {
    with_view(repo, |v| repo.npv(v).expect("prices"))
}

#[test]
fn an_interim_date_pays_its_period_and_shortens_the_far_amount() {
    let interim = d(2026, 8, 14);
    let plain = repo(RepoRate::Fixed(0.02));
    let scheduled = plain
        .clone()
        .with_interest_dates(vec![interim])
        .expect("built");
    let periods = scheduled.interest_periods();
    assert_eq!(periods.len(), 2);
    let (tau1, tau2) = (43.0 / 360.0, 47.0 / 360.0);
    assert!((periods[0].2 - tau1).abs() < 1e-15 && (periods[1].2 - tau2).abs() < 1e-15);

    let cash = plain.cash;
    let (df1, df_end) = with_view(&plain, |v| {
        let curve = plain.repo_curve_of(v).expect("curve");
        (
            curve.discount(interim).expect("df"),
            curve.discount(plain.terms.end).expect("df"),
        )
    });
    // Same cash, interest moved from the far date to its own payment date.
    let by_hand = cash * 0.02 * (df1 * tau1 + df_end * tau2 - df_end * (tau1 + tau2));
    let moved = npv(&scheduled) - npv(&plain);
    assert!((moved - by_hand).abs() < 1e-8, "{moved} vs {by_hand}");
    let far = with_view(&scheduled, |v| scheduled.far_amount(v).expect("far"));
    assert!((far - cash * (1.0 + 0.02 * tau2)).abs() < 1e-8, "{far}");
}

#[test]
fn restruck_at_par_a_scheduled_repo_is_worth_nothing() {
    let scheduled = repo(RepoRate::Fixed(0.01))
        .with_interest_dates(vec![d(2026, 7, 31), d(2026, 8, 31)])
        .expect("built");
    let par = with_view(&scheduled, |v| scheduled.par_rate(v).expect("par"));
    let mut restruck = scheduled.clone();
    restruck.terms.rate = RepoRate::Fixed(par);
    let value = npv(&restruck);
    assert!(value.abs() < 1e-8, "{value} at {par}");
}

#[test]
fn records_carry_each_interest_payment_and_sum_to_the_value() {
    let scheduled = repo(RepoRate::Fixed(0.02))
        .with_interest_dates(vec![d(2026, 8, 14)])
        .expect("built");
    let table = AnyInstrument::Repo(Box::new(scheduled.clone()))
        .cashflow_records(&market())
        .expect("records");
    let Some(Column::Text(kinds)) = table.column("kind") else {
        panic!("kind")
    };
    let Some(Column::Text(directions)) = table.column("direction") else {
        panic!("direction")
    };
    let Some(Column::Number(pv)) = table.column("pv") else {
        panic!("pv")
    };
    assert_eq!(kinds.iter().filter(|k| k.as_str() == "Interest").count(), 1);
    let total: f64 = directions
        .iter()
        .zip(pv)
        .filter(|(d, _)| d.as_str() != "Informational")
        .map(|(_, p)| *p)
        .sum();
    let value = npv(&scheduled);
    assert!((total - value).abs() < 1e-6, "{total} vs {value}");
}

#[test]
fn a_floating_period_pays_its_compounded_interest() {
    let interim = d(2026, 8, 14);
    let (start, end) = (d(2026, 7, 2), d(2026, 9, 30));
    let plain = repo(floating(0.0004));
    let scheduled = plain
        .clone()
        .with_interest_dates(vec![interim])
        .expect("built");
    let cash = plain.cash;
    // Daily compounding on one curve telescopes: P(a)/P(b) − 1 over [a, b].
    let (p0, p1, p2, df1, df_end) = with_view(&plain, |v| {
        let fwd = v.projection();
        let curve = plain.repo_curve_of(v).expect("curve");
        let at = |c: &dyn YieldCurve<f64>, date| c.discount(date).expect("df");
        (
            at(fwd, start),
            at(fwd, interim),
            at(fwd, end),
            at(curve, interim),
            at(curve, end),
        )
    });
    let tau = |a, b| DayCountFraction::Act360.year_fraction(a, b);
    let interest = |pa: f64, pb: f64, a, b| pa / pb - 1.0 + 0.0004 * tau(a, b);
    let expected = cash
        * (interest(p0, p1, start, interim) * df1 + interest(p1, p2, interim, end) * df_end
            - interest(p0, p2, start, end) * df_end);
    let moved = npv(&scheduled) - npv(&plain);
    assert!(
        (moved - expected).abs() < 1e-6 * cash,
        "{moved} vs {expected}"
    );

    // Restruck at its par spread, it is worth nothing.
    let par = with_view(&scheduled, |v| scheduled.par_spread(v).expect("par"));
    let restruck = repo(floating(par))
        .with_interest_dates(vec![interim])
        .expect("built");
    assert!(
        npv(&restruck).abs() < 1e-8 * cash,
        "{} at {par}",
        npv(&restruck)
    );

    // Records carry the interim period and sum to the value.
    let table = AnyInstrument::Repo(Box::new(scheduled.clone()))
        .cashflow_records(&market())
        .expect("records");
    let Some(Column::Text(kinds)) = table.column("kind") else {
        panic!("kind")
    };
    let Some(Column::Text(directions)) = table.column("direction") else {
        panic!("direction")
    };
    let Some(Column::Number(pv)) = table.column("pv") else {
        panic!("pv")
    };
    assert_eq!(kinds.iter().filter(|k| k.as_str() == "Interest").count(), 1);
    let total: f64 = directions
        .iter()
        .zip(pv)
        .filter(|(d, _)| d.as_str() != "Informational")
        .map(|(_, p)| *p)
        .sum();
    assert!((total - npv(&scheduled)).abs() < 1e-6, "{total}");
}

#[test]
fn an_unsupported_schedule_is_refused() {
    let base = repo(RepoRate::Fixed(0.02));
    for dates in [
        vec![d(2026, 7, 2)],
        vec![d(2026, 9, 30)],
        vec![d(2026, 8, 31), d(2026, 8, 1)],
        vec![d(2026, 8, 1), d(2026, 8, 1)],
    ] {
        assert!(
            matches!(
                base.clone().with_interest_dates(dates.clone()),
                Err(RepoError::Malformed(_))
            ),
            "{dates:?}"
        );
    }
    let bsb = base.clone().with_coupons(CouponTreatment::BuySellBack);
    assert!(matches!(
        bsb.with_interest_dates(vec![d(2026, 8, 1)]),
        Err(RepoError::Malformed(_))
    ));
    // A buy/sell-back set after the schedule is refused at pricing.
    let late = base
        .with_interest_dates(vec![d(2026, 8, 1)])
        .expect("built")
        .with_coupons(CouponTreatment::BuySellBack);
    assert!(with_view(&late, |v| late.npv(v)).is_err());
}
