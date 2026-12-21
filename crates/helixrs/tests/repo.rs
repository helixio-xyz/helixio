//! The repo, verified on its own identities: the deposit's three datings on
//! the repo curve, the floating repo at par at the curve's spread, par rates,
//! the package against the bond forward, the margin readings, the records, the
//! special-to-GC cascade and the risk split.
//!
//! No outside figures are pinned here: every check is an identity
//! the trade must satisfy by construction.

use crate::common::{d, eur, usd};
use std::sync::Arc;

use jiff::civil::Date;

use helixrs::curves::spread::RepoSpread;
use helixrs::instruments::repo::{
    CouponTreatment, OpenRepo, Repo, RepoError, RepoRate, RepoSide, RepoTerms, SecuritiesLoan,
    TriPartyAllocation, TriPartyRepo,
};
use helixrs::market::frame::Column;
use helixrs::market::risk::axis_of;
use helixrs::qad::{Adjoint, FirstOrderForward, Tape};
use helixrs::statics::securities::PriceBasis;
use helixrs::{
    AnyInstrument, BondForward, Book, CollateralSpec, CurrencyPair, Curve, CurveId,
    DayCountFraction, FixedRateBond, Frequency, FxRates, MarketContext, PiecewiseDiscount,
    Priceable, PricingError, PricingRiskFactors, RiskAxis, Trade, YieldCurve, forward_price_with,
};

fn as_of() -> Date {
    d(2026, 7, 1)
}
const ISIN: &str = "US0000000003";
const SOFR: &str = "USD-SOFR";

/// A flat continuously-compounded curve referenced at `as_of`.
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

fn spread(pillars: &[(Date, f64)]) -> Arc<Curve> {
    Arc::new(Curve::RepoSpread(
        RepoSpread::new(as_of(), pillars, DayCountFraction::Act360).expect("spread"),
    ))
}

fn usd_discount() -> CurveId {
    CurveId::Discount(CollateralSpec::from(usd()))
}

/// SOFR at 4.2% discounting and projecting; GC at SOFR+3bp/+5bp; the
/// special at GC−220bp/−150bp.
fn market() -> MarketContext {
    MarketContext::new(as_of())
        .with_discount(CollateralSpec::from(usd()), Arc::new(flat(0.042)))
        .with_projection(SOFR, Arc::new(flat(0.042)))
        .with_repo_spread(
            "USD",
            spread(&[(d(2026, 8, 1), 0.0003), (d(2026, 10, 1), 0.0005)]),
            usd_discount(),
        )
        .with_repo_spread(
            ISIN,
            spread(&[(d(2026, 8, 1), -0.0220), (d(2026, 10, 1), -0.0150)]),
            CurveId::Repo("USD".to_owned()),
        )
}

/// A 4% semiannual bond paying 15 Feb / 15 Aug.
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

fn terms(side: RepoSide, start: Date, end: Date, rate: RepoRate) -> RepoTerms {
    RepoTerms {
        side,
        currency: usd(),
        start,
        end,
        rate,
        day_count: DayCountFraction::Act360,
        margin_ratio: 1.0,
        margin_basis: PriceBasis::Dirty,
    }
}

const NOMINAL: f64 = 10_000_000.0;

/// The bond's spot dirty price on the discount curve.
fn spot_dirty(m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let disc = view.curve(&usd_discount()).expect("discount");
    forward_price_with(&bond(), as_of(), &disc, &disc, PriceBasis::Dirty).expect("prices")
}

fn reverse(start: Date, end: Date, rate: f64) -> Repo {
    Repo::new(
        terms(RepoSide::ReverseRepo, start, end, RepoRate::Fixed(rate)),
        bond(),
        helixrs::RepoAmount::Nominal(NOMINAL),
        100.0,
    )
    .expect("well formed")
    .financed_on_security(ISIN, None)
}

fn npv<P: Priceable<f64> + PricingRiskFactors>(product: &P, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    product
        .npv(
            &view
                .resolve(&product.risk_factors().expect("declares"))
                .expect("resolves"),
        )
        .expect("prices")
}

fn with_view<T>(
    repo: &Repo,
    m: &MarketContext,
    f: impl FnOnce(&helixrs::PricingView<'_, f64>) -> T,
) -> T {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let factors = repo.risk_factors().expect("declares");
    let resolved = view.resolve(&factors).expect("resolves");
    f(&resolved)
}

fn repo_df(repo: &Repo, m: &MarketContext, date: Date) -> f64 {
    with_view(repo, m, |v| {
        repo.repo_curve_of(v)
            .expect("curve")
            .discount(date)
            .expect("reads")
    })
}

fn far(repo: &Repo, m: &MarketContext) -> f64 {
    with_view(repo, m, |v| repo.far_amount(v).expect("far"))
}

// --- construction ----------------------------------------------------------------------

#[test]
fn a_cross_currency_repo_without_an_fx_rate_is_refused() {
    let mut t = terms(
        RepoSide::Repo,
        d(2026, 7, 1),
        d(2026, 8, 1),
        RepoRate::Fixed(0.04),
    );
    t.currency = eur();
    let err = Repo::new(t, bond(), helixrs::RepoAmount::Cash(1_000_000.0), 100.0)
        .expect_err("cross currency");
    assert!(err.to_string().contains("FX rate"), "{err}");
}

#[test]
fn malformed_terms_are_refused() {
    let bad_dates = Repo::new(
        terms(
            RepoSide::Repo,
            d(2026, 8, 1),
            d(2026, 7, 1),
            RepoRate::Fixed(0.04),
        ),
        bond(),
        helixrs::RepoAmount::Cash(1_000_000.0),
        100.0,
    );
    assert!(matches!(bad_dates, Err(RepoError::Malformed(_))));
    let mut t = terms(
        RepoSide::Repo,
        d(2026, 7, 1),
        d(2026, 8, 1),
        RepoRate::Fixed(0.04),
    );
    t.margin_ratio = 0.0;
    assert!(matches!(
        Repo::new(t, bond(), helixrs::RepoAmount::Cash(1_000_000.0), 100.0),
        Err(RepoError::Malformed(_))
    ));
    assert!(matches!(
        Repo::new(
            terms(
                RepoSide::Repo,
                d(2026, 7, 1),
                d(2026, 8, 1),
                RepoRate::Fixed(0.04)
            ),
            bond(),
            helixrs::RepoAmount::Cash(-1.0),
            100.0
        ),
        Err(RepoError::Malformed(_))
    ));
}

#[test]
fn the_two_constructors_agree() {
    let mut t = terms(
        RepoSide::Repo,
        d(2026, 7, 1),
        d(2026, 8, 1),
        RepoRate::Fixed(0.04),
    );
    t.margin_ratio = 1.05;
    let from_nominal = Repo::new(
        t.clone(),
        bond(),
        helixrs::RepoAmount::Nominal(NOMINAL),
        99.5,
    )
    .expect("built");
    let from_cash = Repo::new(
        t,
        bond(),
        helixrs::RepoAmount::Cash(from_nominal.cash),
        99.5,
    )
    .expect("built");
    assert!(
        (from_cash.face - NOMINAL).abs() < 1e-6,
        "{}",
        from_cash.face
    );
    assert_eq!(from_cash.cash, from_nominal.cash);
}

// --- value -------------------------------------------------------------------------------

#[test]
fn a_reverse_repo_is_the_repo_with_its_sign_flipped() {
    let m = market();
    let lend = reverse(d(2026, 7, 1), d(2026, 9, 30), 0.02);
    let mut borrow = lend.clone();
    borrow.terms.side = RepoSide::Repo;
    assert_eq!(npv(&lend, &m) + npv(&borrow, &m), 0.0);
}

#[test]
fn the_lifecycle_follows_the_deposit_datings() {
    let start = d(2026, 7, 6);
    let end = d(2026, 7, 27);
    // The market holds only the special's whole curve: name that key alone.
    let repo = reverse(start, end, 0.02).financed_on(ISIN);
    let n = repo.cash;
    let f = n * (1.0 + 0.02 * 21.0 / 360.0);
    for (when, expect) in [
        ("before start", Some(true)),
        ("started", Some(false)),
        ("on the end", None),
    ] {
        let at = match when {
            "before start" => as_of(),
            "started" => d(2026, 7, 13),
            _ => end,
        };
        let m = MarketContext::new(at)
            .with_discount(CollateralSpec::from(usd()), Arc::new(rebased(at, 0.042)))
            .with_repo_curve(ISIN, Arc::new(rebased(at, 0.03)));
        let value = npv(&repo, &m);
        let direct = AnyInstrument::Repo(Box::new(repo.clone()))
            .npv(&m)
            .expect("direct");
        assert_eq!(direct, value);
        let p = |date| repo_df(&repo, &m, date);
        match expect {
            Some(true) => assert!((value - (f * p(end) - n * p(start))).abs() < 1e-6),
            Some(false) => assert!((value - f * p(end)).abs() < 1e-6),
            None => assert_eq!(value, 0.0),
        }
    }
    // After the end: nothing.
    let after = d(2026, 8, 3);
    let m = MarketContext::new(after)
        .with_discount(CollateralSpec::from(usd()), Arc::new(rebased(after, 0.042)))
        .with_repo_curve(ISIN, Arc::new(rebased(after, 0.03)));
    assert_eq!(npv(&repo, &m), 0.0);
}

/// A flat curve referenced at `at`.
fn rebased(at: Date, z: f64) -> Curve {
    let pillars: Vec<(Date, f64)> = [d(2028, 7, 1), d(2038, 7, 1)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(at, date);
            (date, (-z * t).exp())
        })
        .collect();
    Curve::Piecewise(PiecewiseDiscount::from_discount_factors(at, &pillars).expect("flat"))
}

#[test]
fn interest_follows_the_stated_day_count() {
    let m = market();
    let cash = 120_079_973.70;
    let rate = 0.1032;
    let (start, end) = (d(2026, 7, 2), d(2026, 7, 9));
    let mut a360 = terms(RepoSide::Repo, start, end, RepoRate::Fixed(rate));
    let repo360 = Repo::new(a360.clone(), bond(), helixrs::RepoAmount::Cash(cash), 100.0)
        .expect("built")
        .financed_on_security(ISIN, None);
    a360.day_count = DayCountFraction::Act365Fixed;
    let repo365 = Repo::new(a360, bond(), helixrs::RepoAmount::Cash(cash), 100.0)
        .expect("built")
        .financed_on_security(ISIN, None);
    let i360 = far(&repo360, &m) - cash;
    let i365 = far(&repo365, &m) - cash;
    assert!((i360 - cash * rate * 7.0 / 360.0).abs() < 1e-6, "{i360}");
    assert!((i365 - cash * rate * 7.0 / 365.0).abs() < 1e-6, "{i365}");
    assert!((i360 / i365 - 365.0 / 360.0).abs() < 1e-12);
}

#[test]
fn a_floating_repo_at_the_curve_spread_is_at_par() {
    // GC alone, a flat +4bp, over the SOFR curve that also projects SOFR.
    let m = MarketContext::new(as_of())
        .with_discount(CollateralSpec::from(usd()), Arc::new(flat(0.042)))
        .with_projection(SOFR, Arc::new(flat(0.042)))
        .with_repo_spread("USD", spread(&[(d(2026, 8, 1), 0.0004)]), usd_discount());
    for end in [
        d(2026, 7, 8),
        d(2026, 8, 3),
        d(2026, 10, 1),
        d(2027, 1, 4),
        d(2027, 7, 1),
    ] {
        let repo = Repo::new(
            terms(
                RepoSide::ReverseRepo,
                as_of(),
                end,
                RepoRate::Floating {
                    index: SOFR.to_owned(),
                    spread: 0.0004,
                },
            ),
            bond(),
            helixrs::RepoAmount::Cash(1_000_000.0),
            100.0,
        )
        .expect("built");
        assert!(repo.accrued_strip(as_of()).is_none());
        let strip = repo
            .accrued_strip(end.tomorrow().expect("next day"))
            .expect("floating accrual");
        assert_eq!((strip.accrual_start, strip.accrual_end), (as_of(), end));
        assert_eq!(strip.index, SOFR);
        let value = npv(&repo, &m);
        assert!(value.abs() < 1e-10 * repo.cash, "{end}: {value}");
        let par = with_view(&repo, &m, |v| repo.par_spread(v).expect("par"));
        assert!((par - 0.0004).abs() < 1e-14, "{end}: par spread {par}");
    }
}

#[test]
fn restruck_at_par_a_repo_is_worth_nothing() {
    let m = market();
    for coupons in [CouponTreatment::Classic, CouponTreatment::BuySellBack] {
        let repo = reverse(d(2026, 7, 2), d(2026, 9, 30), 0.01).with_coupons(coupons);
        let par = with_view(&repo, &m, |v| repo.par_rate(v).expect("par"));
        let mut restruck = repo.clone();
        restruck.terms.rate = RepoRate::Fixed(par);
        let value = npv(&restruck, &m);
        assert!(
            value.abs() < 1e-10 * repo.cash,
            "{coupons:?}: {value} at {par}"
        );
        let spread = with_view(&repo, &m, |v| repo.par_spread(v).expect("spread"));
        assert!((spread - (0.01 - par)).abs() < 1e-15);
    }
}

// --- the package ---------------------------------------------------------------------------

/// A spot-starting reverse buy/sell-back whose cash is the dirty value of the
/// collateral, over the 15 Aug coupon.
fn package_trade(rate: f64, coupons: CouponTreatment, m: &MarketContext) -> Repo {
    let dirty = spot_dirty(m);
    Repo::new(
        terms(
            RepoSide::ReverseRepo,
            as_of(),
            d(2026, 9, 30),
            RepoRate::Fixed(rate),
        ),
        bond(),
        helixrs::RepoAmount::Nominal(NOMINAL),
        dirty,
    )
    .expect("built")
    .financed_on_security(ISIN, None)
    .with_coupons(coupons)
}

#[test]
fn a_classic_package_is_its_cash_leg() {
    let m = market();
    let repo = package_trade(0.02, CouponTreatment::Classic, &m);
    assert_eq!(repo.window.len(), 1, "the 15 Aug coupon is in the term");
    let package = repo.package_value(&m).expect("package");
    let value = npv(&repo, &m);
    assert!(
        ((package - value) / value).abs() < 1e-10,
        "{package} vs {value}"
    );
}

#[test]
fn a_buy_sell_back_package_is_the_bond_forwards_payoff_on_the_repo_curve() {
    let m = market();
    let end = d(2026, 9, 30);
    let repo = package_trade(0.02, CouponTreatment::BuySellBack, &m);
    let f = far(&repo, &m);
    let forward = BondForward::new(bond(), NOMINAL, f * 100.0 / NOMINAL, end, end, ISIN)
        .expect("forward")
        .with_strike_basis(helixrs::PriceBasis::Dirty);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let p_disc = view
        .curve(&usd_discount())
        .expect("disc")
        .discount(end)
        .expect("df");
    let payoff = npv(&forward, &m) / p_disc;
    let p_repo = repo_df(&repo, &m, end);
    let package = repo.package_value(&m).expect("package");
    let expect = -payoff * p_repo;
    assert!(
        ((package - expect) / expect).abs() < 1e-10,
        "{package} vs {expect}"
    );
}

#[test]
fn the_package_is_zero_at_the_forward_implied_far_amount() {
    let m = market();
    let end = d(2026, 9, 30);
    // The far amount is linear in the rate: solve it to the forward price.
    let at = |r| far(&package_trade(r, CouponTreatment::BuySellBack, &m), &m);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let disc = view.curve(&usd_discount()).expect("disc");
    let repo_curve = view.curve(&CurveId::Repo(ISIN.to_owned())).expect("repo");
    let fwd =
        forward_price_with(&bond(), end, &disc, &repo_curve, PriceBasis::Dirty).expect("forward");
    let target = fwd * NOMINAL / 100.0;
    let (f0, f1) = (at(0.0), at(0.01));
    let r = (target - f0) / (f1 - f0) * 0.01;
    let quoted = package_trade(0.02, CouponTreatment::BuySellBack, &m)
        .package_par_rate(&m)
        .expect("package par");
    assert!((quoted - r).abs() < 1e-12);
    let repo = package_trade(quoted, CouponTreatment::BuySellBack, &m);
    let package = repo.package_value(&m).expect("package");
    assert!(package.abs() < 1e-10 * repo.cash, "{package}");
}

#[test]
fn coupon_free_the_cash_leg_is_zero_at_the_forward_implied_rate() {
    let m = market();
    let end = d(2026, 8, 3);
    let dirty = spot_dirty(&m);
    let build = |r| {
        Repo::new(
            terms(RepoSide::ReverseRepo, as_of(), end, RepoRate::Fixed(r)),
            bond(),
            helixrs::RepoAmount::Nominal(NOMINAL),
            dirty,
        )
        .expect("built")
        .financed_on_security(ISIN, None)
    };
    assert!(build(0.0).window.is_empty());
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let disc = view.curve(&usd_discount()).expect("disc");
    let repo_curve = view.curve(&CurveId::Repo(ISIN.to_owned())).expect("repo");
    let fwd =
        forward_price_with(&bond(), end, &disc, &repo_curve, PriceBasis::Dirty).expect("forward");
    let tau = DayCountFraction::Act360.year_fraction(as_of(), end);
    let r = (fwd / dirty - 1.0) / tau;
    let repo = build(r);
    let value = npv(&repo, &m);
    assert!(value.abs() < 1e-10 * repo.cash, "{value}");
}

// --- margin --------------------------------------------------------------------------------

#[test]
fn the_haircut_follows_gmra() {
    let mut t = terms(
        RepoSide::Repo,
        as_of(),
        d(2026, 8, 3),
        RepoRate::Fixed(0.04),
    );
    t.margin_ratio = 1.02;
    let repo = Repo::new(t, bond(), helixrs::RepoAmount::Cash(1_000_000.0), 100.0).expect("built");
    assert!((repo.haircut() - (1.0 - 1.0 / 1.02)).abs() < 1e-16);
    assert!((repo.haircut() - 0.02).abs() > 3e-4);
}

#[test]
fn cash_from_collateral_at_a_margin_ratio_and_its_excess() {
    let mut t = terms(
        RepoSide::Repo,
        as_of(),
        d(2026, 8, 3),
        RepoRate::Fixed(0.0085),
    );
    t.margin_ratio = 1.25;
    t.margin_basis = PriceBasis::Clean;
    let repo = Repo::new(
        t,
        bond(),
        helixrs::RepoAmount::Nominal(1_000_000.0),
        97.856_943_7,
    )
    .expect("built")
    .financed_on_security(ISIN, None);
    assert!((repo.cash - 782_855.55).abs() < 0.005, "{}", repo.cash);
    let at_price = repo.margin_at(&market(), 97.856_943_7).expect("margin");
    assert!(at_price.excess.abs() < 1e-6, "{at_price:?}");
    assert_eq!(at_price.exposure, repo.cash);
    // Off its curves the collateral is valued on the clean basis it margins on.
    let off_curves = repo.margin(&market()).expect("margin");
    let clean = spot_dirty(&market()) - bond().accrued(as_of());
    assert!((off_curves.collateral_value - 1_000_000.0 * clean / 100.0).abs() < 1e-6);
}

// --- records --------------------------------------------------------------------------------

#[test]
fn records_sum_to_the_value_and_show_the_manufactured_coupon() {
    let m = market();
    let repo = reverse(d(2026, 7, 2), d(2026, 9, 30), 0.02);
    let instrument = AnyInstrument::Repo(Box::new(repo.clone()));
    let table = instrument.cashflow_records(&m).expect("records");
    let text = |name| match table.column(name) {
        Some(Column::Text(v)) => v.clone(),
        other => panic!("{name}: {other:?}"),
    };
    let kinds = text("kind");
    let directions = text("direction");
    let Some(Column::Number(pv)) = table.column("pv") else {
        panic!("pv")
    };
    let total: f64 = directions
        .iter()
        .zip(pv)
        .filter(|(d, _)| d.as_str() != "Informational")
        .map(|(_, p)| *p)
        .sum();
    let value = npv(&repo, &m);
    assert!(
        ((total - value) / value).abs() < 1e-12,
        "{total} vs {value}"
    );
    assert_eq!(
        kinds
            .iter()
            .filter(|k| k.as_str() == "ManufacturedCoupon")
            .count(),
        1
    );
}

// --- the cascade ------------------------------------------------------------------------------

#[test]
fn no_special_prices_as_gc() {
    let m = MarketContext::new(as_of())
        .with_discount(CollateralSpec::from(usd()), Arc::new(flat(0.042)))
        .with_repo_spread("USD", spread(&[(d(2026, 8, 1), 0.0003)]), usd_discount());
    let cascade = reverse(as_of(), d(2026, 9, 30), 0.02);
    let named = cascade.clone().financed_on("USD");
    assert_eq!(npv(&cascade, &m), npv(&named, &m));
    // Where the security's own spread is marked, it prices there instead.
    let special = market();
    assert_eq!(
        npv(&cascade, &special),
        npv(&cascade.clone().financed_on(ISIN), &special),
        "the security tier"
    );
    assert_ne!(npv(&cascade, &special), npv(&named, &special));
}

#[test]
fn a_missing_gc_is_refused_naming_it() {
    let mut t = terms(
        RepoSide::ReverseRepo,
        as_of(),
        d(2026, 9, 30),
        RepoRate::Fixed(0.02),
    );
    t.currency = eur();
    let eur_bond = FixedRateBond::bullet(
        eur(),
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        Frequency::Annual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("bond");
    let repo = Repo::new(t, eur_bond, helixrs::RepoAmount::Cash(1_000_000.0), 100.0)
        .expect("built")
        .financed_on_security("DE0000000001", None);
    let m = MarketContext::new(as_of())
        .with_discount(CollateralSpec::from(eur()), Arc::new(flat(0.02)));
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let err = view
        .resolve(&repo.risk_factors().expect("declares"))
        .expect_err("no GC");
    assert!(
        matches!(&err, PricingError::MissingCurve { key, .. } if key == "repo(EUR)"),
        "{err:?}"
    );
}

// --- risk ---------------------------------------------------------------------------------------

#[test]
fn risk_splits_onto_the_base_and_the_spreads_and_modes_agree() {
    let m = market();
    let repo = reverse(d(2026, 7, 2), d(2026, 9, 30), 0.02);
    let book = Book::new()
        .with(Trade::new(
            "REPO-1",
            AnyInstrument::Repo(Box::new(repo.clone())),
            1.0,
        ))
        .reporting_in(usd());
    let (value, risk) = book.risk_on(&m).expect("risks");
    assert_eq!(value, npv(&repo, &m));
    let rows = |id: &CurveId, axis| {
        risk.entries()
            .iter()
            .filter(|e| e.id.curve() == Some(id) && e.value != 0.0)
            .inspect(|e| assert_eq!(axis_of(&e.id), Some(axis)))
            .count()
    };
    assert!(rows(&usd_discount(), RiskAxis::Rate) > 0);
    assert!(rows(&CurveId::Repo("USD".to_owned()), RiskAxis::Repo) > 0);
    assert!(rows(&CurveId::Repo(ISIN.to_owned()), RiskAxis::Repo) > 0);

    let factors = repo.risk_factors().expect("declares");
    let forward_mode: f64 = {
        let lifted = m.lift::<FirstOrderForward<f64>>();
        let out: FirstOrderForward<f64> = repo
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    let reverse_mode: f64 = {
        let mut tape = Tape::<f64>::empty();
        let _rec = tape.record();
        let mut lifted = m.lift::<Adjoint<f64>>();
        lifted.register(&mut tape);
        let out: Adjoint<f64> = repo
            .npv(
                &m.view(&lifted)
                    .expect("layout")
                    .resolve(&factors)
                    .expect("resolves"),
            )
            .expect("prices");
        out.value()
    };
    assert_eq!(value, forward_mode);
    assert_eq!(value, reverse_mode);
}

// --- templates ---------------------------------------------------------------------------------

#[test]
fn a_template_hands_its_conventions_to_the_trade() {
    use helixrs::statics::templates::{AnyTemplate, registry};
    use helixrs::{Period, PeriodUnit};
    let Some(AnyTemplate::Repo(gbp)) = registry::lookup("GBP-GC-REPO") else {
        panic!("GBP-GC-REPO is registered")
    };
    let start = d(2026, 7, 1);
    let end = gbp.end_after(start, Period::new(1, PeriodUnit::Month));
    let terms =
        RepoTerms::from_template(&gbp, RepoSide::Repo, start, end, gbp.floating(0.0005), 1.02)
            .expect("terms");
    assert_eq!(terms.day_count, DayCountFraction::Act365Fixed);
    assert_eq!(
        terms.rate,
        RepoRate::Floating {
            index: "GBP-SONIA".to_owned(),
            spread: 0.0005
        }
    );
    assert_eq!(terms.margin_basis, PriceBasis::Dirty);
    assert_eq!(
        end,
        d(2026, 8, 3),
        "1 Aug 2026 is a Saturday: modified following"
    );
}

// --- ex-dividend collateral -----------------------------------------------------------------

/// The fixture bond trading ex-dividend ten calendar days before each coupon:
/// the 15 Aug coupon goes ex after 5 Aug.
fn ex_div_bond() -> FixedRateBond {
    use helixrs::{DayType, ExDivRule};
    bond().with_ex_div(ExDivRule {
        days: 10,
        day_type: DayType::Calendar,
    })
}

fn ex_div_trade(start: Date, end: Date, coupons: CouponTreatment, m: &MarketContext) -> Repo {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let disc = view.curve(&usd_discount()).expect("discount");
    let dirty: f64 = forward_price_with(&ex_div_bond(), as_of(), &disc, &disc, PriceBasis::Dirty)
        .expect("prices");
    Repo::new(
        terms(RepoSide::ReverseRepo, start, end, RepoRate::Fixed(0.02)),
        ex_div_bond(),
        helixrs::RepoAmount::Nominal(NOMINAL),
        dirty,
    )
    .expect("built")
    .financed_on_security(ISIN, None)
    .with_coupons(coupons)
}

#[test]
fn a_coupon_gone_ex_inside_the_term_belongs_to_the_lender() {
    let m = market();
    // Returned on 10 Aug, ex-dividend: the 15 Aug coupon, paid after the far
    // date, is the lender's.
    let held = ex_div_trade(as_of(), d(2026, 8, 10), CouponTreatment::Classic, &m);
    assert_eq!(held.window.len(), 1);
    assert_eq!(held.window[0].date, d(2026, 8, 15));
    assert!(held.window[0].paid_after(held.terms.end));
    // Received on 10 Aug, already ex: the coupon was never the lender's.
    let bought_ex = ex_div_trade(d(2026, 8, 10), d(2026, 9, 30), CouponTreatment::Classic, &m);
    assert!(bought_ex.window.is_empty());
    // Returned on 5 Aug, the ex-dividend date itself: still cum, so the coupon
    // goes back with the bond.
    let cum = ex_div_trade(as_of(), d(2026, 8, 5), CouponTreatment::Classic, &m);
    assert!(cum.window.is_empty());
}

#[test]
fn ex_dividend_packages_keep_their_identities() {
    let m = market();
    let end = d(2026, 8, 10);
    let classic = ex_div_trade(as_of(), end, CouponTreatment::Classic, &m);
    let package = classic.package_value(&m).expect("package");
    let value = npv(&classic, &m);
    assert!(
        ((package - value) / value).abs() < 1e-10,
        "{package} vs {value}"
    );

    let bsb = ex_div_trade(as_of(), end, CouponTreatment::BuySellBack, &m);
    let f = far(&bsb, &m);
    let forward = BondForward::new(ex_div_bond(), NOMINAL, f * 100.0 / NOMINAL, end, end, ISIN)
        .expect("forward")
        .with_strike_basis(helixrs::PriceBasis::Dirty);
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let p_disc = view
        .curve(&usd_discount())
        .expect("disc")
        .discount(end)
        .expect("df");
    let expect = -npv(&forward, &m) / p_disc * repo_df(&bsb, &m, end);
    let package = bsb.package_value(&m).expect("package");
    assert!(
        ((package - expect) / expect).abs() < 1e-10,
        "{package} vs {expect}"
    );
    // The netted coupon is carried back five days at the repo rate.
    let c = 2.0 * NOMINAL / 100.0;
    let carried = 1.0 - 0.02 * 5.0 / 360.0;
    let gross = bsb.cash * (1.0 + 0.02 * DayCountFraction::Act360.year_fraction(as_of(), end));
    assert!((f - (gross - c * carried)).abs() < 1e-6, "{f}");
}

#[test]
fn an_open_repo_is_the_repo_ending_the_next_business_day() {
    let open =
        OpenRepo::new(reverse(d(2026, 6, 1), d(2026, 9, 1), 0.02), "USNY").expect("held open");
    // Booked, it ends the business day after its start.
    assert_eq!(open.repo.terms.end, d(2026, 6, 2));
    // Thursday 2 July 2026 ends on Monday 6 July: Friday 3 July observes
    // Independence Day in New York.
    assert_eq!(
        open.on(d(2026, 7, 2)).expect("dated").terms.end,
        d(2026, 7, 6)
    );
    assert!(open.terminate(d(2026, 7, 3)).is_err());
    assert!(open.terminate(d(2026, 7, 4)).is_err());
    assert!(OpenRepo::new(open.repo.clone(), "UNKNOWN").is_err());
    // On the valuation day it is that repo exactly.
    let m = market();
    let dated = open.on(as_of()).expect("dated");
    assert_eq!(npv(&open, &m), npv(&dated, &m));
    assert_eq!(
        npv(&open.terminate(dated.terms.end).unwrap(), &m),
        npv(&dated, &m)
    );
    assert!(dated.terms.end > as_of());
    // An open repo has no interim interest dates.
    let scheduled = reverse(d(2026, 6, 1), d(2026, 9, 1), 0.02)
        .with_interest_dates(vec![d(2026, 7, 1)])
        .expect("inside the term");
    assert!(OpenRepo::new(scheduled, "USNY").is_err());
}

/// EUR cash against the USD bond, sized at a contract EURUSD of 1.10; the
/// market's spot is 1.08 and the bond is valued on its own USD curve.
#[test]
fn a_cross_currency_repo_sizes_at_its_rate_and_margins_at_spot() {
    let euro_terms = |side, rate| {
        let mut t = terms(side, d(2026, 7, 2), d(2026, 9, 30), RepoRate::Fixed(rate));
        t.currency = eur();
        t.margin_ratio = 1.02;
        t
    };
    let (cash, price, fx) = (1_000_000.0, 99.5, 1.10);
    let xccy = Repo::cross_currency(
        euro_terms(RepoSide::ReverseRepo, 0.02),
        bond(),
        helixrs::RepoAmount::Cash(cash),
        price,
        fx,
    )
    .expect("sized at the contract rate")
    .financed_on("EUR");
    // EUR 1m at 102% is EUR 1.02m of collateral: USD 1.122m at 99.5.
    assert!((xccy.face - cash * 1.02 * 100.0 / (price * fx)).abs() < 1e-9);
    let m = MarketContext::new(as_of())
        .with_discount(CollateralSpec::from(usd()), Arc::new(flat(0.042)))
        .with_discount(CollateralSpec::from(eur()), Arc::new(flat(0.021)))
        .with_repo_spread(
            "EUR",
            spread(&[(d(2026, 10, 1), 0.0002)]),
            CurveId::Discount(CollateralSpec::from(eur())),
        )
        .with_fx_rates(
            FxRates::from_quotes(&[(CurrencyPair::new(eur(), usd()), 1.08)]).expect("a quote"),
        );
    // The cash leg is the same repo's whatever the bond: EUR cash on the EUR
    // repo curve, the bond's coupons manufactured outside the value.
    let euro_bond = FixedRateBond::bullet(
        eur(),
        d(2025, 5, 15),
        d(2033, 8, 15),
        0.04,
        Frequency::SemiAnnual,
        DayCountFraction::ActActIcma,
        100.0,
    )
    .expect("well formed");
    let same = Repo::new(
        euro_terms(RepoSide::ReverseRepo, 0.02),
        euro_bond,
        helixrs::RepoAmount::Cash(cash),
        price,
    )
    .expect("one currency")
    .financed_on("EUR");
    assert_eq!(npv(&xccy, &m), npv(&same, &m));
    // Margin: the USD bond on its USD curve, converted to EUR at spot.
    let margin = xccy.margin(&m).expect("a margin");
    let usd = with_view(&xccy, &m, |v| {
        let curve = v.foreign.as_ref().expect("the collateral's curve");
        forward_price_with(&bond(), as_of(), curve, curve, PriceBasis::Dirty).expect("prices")
    });
    let in_euros = xccy.face * usd / 100.0 / 1.08;
    assert!(
        (margin.collateral_value - in_euros).abs() < 1e-6,
        "{} vs {in_euros}",
        margin.collateral_value
    );
    // A buy/sell-back would net USD coupons into EUR cash: refused.
    let netted = xccy.clone().with_coupons(CouponTreatment::BuySellBack);
    assert!(with_view(&netted, &m, |v| netted.npv(v)).is_err());
    // The package values the USD bond on its own curve at spot, where the
    // bond received, the bond returned and the coupons manufactured back net
    // to nothing: the package is the cash leg.
    let package = xccy.package_value(&m).expect("a package");
    assert!(
        (package - npv(&xccy, &m)).abs() < 1e-9 * xccy.face,
        "{package} vs {}",
        npv(&xccy, &m)
    );
    // An FX rate on a single-currency repo is refused.
    assert!(
        Repo::cross_currency(
            terms(
                RepoSide::Repo,
                d(2026, 7, 2),
                d(2026, 9, 30),
                RepoRate::Fixed(0.02)
            ),
            bond(),
            helixrs::RepoAmount::Cash(cash),
            price,
            fx
        )
        .is_err()
    );
}

/// The special lent for 40bp: against other securities it is the fee alone,
/// against cash it is also the repo at the rebate; lender and borrower sum to
/// nothing.
#[test]
fn a_securities_loan_earns_its_fee_on_the_bonds_value() {
    let m = market();
    let lent = |side, rebate: f64| {
        Repo::new(
            terms(side, d(2026, 7, 2), d(2026, 9, 30), RepoRate::Fixed(rebate)),
            bond(),
            helixrs::RepoAmount::Nominal(NOMINAL),
            spot_dirty(&m),
        )
        .expect("well formed")
        .financed_on_security(ISIN, None)
    };
    let fee = 0.0040;
    let against_bonds = SecuritiesLoan::new(
        lent(RepoSide::Repo, 0.0),
        fee,
        helixrs::LoanCollateral::Securities,
    )
    .expect("a loan");
    let value = npv(&against_bonds, &m);
    // About the fee on today's value over the term, paid at the end on the
    // cash curve: within the forward's drift and the August coupon's drop.
    let tau = DayCountFraction::Act360.year_fraction(d(2026, 7, 2), d(2026, 9, 30));
    let paid = with_view(&lent(RepoSide::Repo, 0.0), &m, |v| {
        v.disc.discount(d(2026, 9, 30)).expect("reads")
    });
    let rough = fee * tau * NOMINAL * spot_dirty(&m) / 100.0 * paid;
    assert!(
        value > 0.0 && ((value - rough) / rough).abs() < 1e-2,
        "{value} vs {rough}"
    );
    let borrowed = SecuritiesLoan::new(
        lent(RepoSide::ReverseRepo, 0.0),
        fee,
        helixrs::LoanCollateral::Securities,
    )
    .expect("a loan");
    assert!((value + npv(&borrowed, &m)).abs() < 1e-9);
    // Against cash at a rebate: the repo at the rebate, plus the fee.
    let cash = SecuritiesLoan::new(
        lent(RepoSide::Repo, 0.01),
        fee,
        helixrs::LoanCollateral::Cash,
    )
    .expect("a loan");
    let repo = lent(RepoSide::Repo, 0.01);
    assert!((npv(&cash, &m) - (npv(&repo, &m) + value)).abs() < 1e-9 * NOMINAL);
    // A buy/sell-back loan is refused.
    let bsb = lent(RepoSide::Repo, 0.0).with_coupons(CouponTreatment::BuySellBack);
    assert!(SecuritiesLoan::new(bsb, fee, helixrs::LoanCollateral::Securities).is_err());
}

/// Paid monthly, the fee is each month's daily accrual paid on the month's
/// end: exactly three loans, one per month, each paid at its own end. Against
/// cash the rebate pays on the same dates, as the scheduled repo does.
#[test]
fn a_securities_loan_paid_monthly_pays_each_months_fee_on_its_end() {
    let m = market();
    let (start, end) = (d(2026, 7, 2), d(2026, 9, 30));
    let months = [d(2026, 7, 31), d(2026, 8, 31)];
    let lent = |from, to, rebate: f64| {
        Repo::new(
            terms(RepoSide::Repo, from, to, RepoRate::Fixed(rebate)),
            bond(),
            helixrs::RepoAmount::Nominal(NOMINAL),
            spot_dirty(&m),
        )
        .expect("well formed")
        .financed_on_security(ISIN, None)
    };
    let fee = 0.0040;
    let monthly = SecuritiesLoan::new(
        lent(start, end, 0.0)
            .with_interest_dates(months.to_vec())
            .expect("inside the term"),
        fee,
        helixrs::LoanCollateral::Securities,
    )
    .expect("a loan");
    let bounds = [start, months[0], months[1], end];
    let by_month: f64 = bounds
        .windows(2)
        .map(|w| {
            npv(
                &SecuritiesLoan::new(
                    lent(w[0], w[1], 0.0),
                    fee,
                    helixrs::LoanCollateral::Securities,
                )
                .expect("a loan"),
                &m,
            )
        })
        .sum();
    let value = npv(&monthly, &m);
    assert!(
        (value - by_month).abs() < 1e-9 * NOMINAL,
        "{value} vs {by_month}"
    );
    let at_end = npv(
        &SecuritiesLoan::new(
            lent(start, end, 0.0),
            fee,
            helixrs::LoanCollateral::Securities,
        )
        .expect("a loan"),
        &m,
    );
    assert!(
        value > at_end,
        "paid sooner on a positive curve is worth more"
    );

    let scheduled = lent(start, end, 0.01)
        .with_interest_dates(months.to_vec())
        .expect("inside the term");
    let cash =
        SecuritiesLoan::new(scheduled.clone(), fee, helixrs::LoanCollateral::Cash).expect("a loan");
    assert!((npv(&cash, &m) - (npv(&scheduled, &m) + value)).abs() < 1e-9 * NOMINAL);
}

/// Cash against the agent's basket under the schedule's key, which the market
/// lacks here, so it finances on general collateral: the cash leg is the plain
/// repo's, and margin counts each bond net of its haircut.
#[test]
fn a_tri_party_repo_is_its_cash_leg_and_margins_its_basket() {
    let m = market();
    let t = terms(
        RepoSide::ReverseRepo,
        d(2026, 7, 2),
        d(2026, 9, 30),
        RepoRate::Fixed(0.02),
    );
    let held = |face, haircut| TriPartyAllocation {
        bond: bond(),
        face,
        haircut,
    };
    let cash = 10_000_000.0;
    let tri = TriPartyRepo::new(
        t.clone(),
        cash,
        "TRIPARTY-UST",
        vec![held(6_000_000.0, 0.02), held(5_000_000.0, 0.05)],
    )
    .expect("a basket");
    let plain = Repo::new(t.clone(), bond(), helixrs::RepoAmount::Cash(cash), 100.0)
        .expect("a repo")
        .financed_on("USD");
    assert_eq!(npv(&tri, &m), npv(&plain, &m));
    let margin = tri.margin(&m).expect("a margin");
    let dirty = spot_dirty(&m);
    let value = 11_000_000.0 * dirty / 100.0;
    let eligible = (6_000_000.0 * 0.98 + 5_000_000.0 * 0.95) * dirty / 100.0;
    assert!((margin.collateral_value - value).abs() < 1e-6);
    assert!((margin.excess - (eligible - margin.exposure)).abs() < 1e-6);
    assert!((margin.collateral_value - margin.required - margin.excess).abs() < 1e-6);
    // An empty basket, a haircut of one, or a bond in another currency is refused.
    assert!(TriPartyRepo::new(t.clone(), cash, "TRIPARTY-UST", vec![]).is_err());
    assert!(TriPartyRepo::new(t.clone(), cash, "TRIPARTY-UST", vec![held(1e6, 1.0)]).is_err());
}

#[test]
fn a_loan_reprices_at_ex_dividend_and_payment_and_preserves_curve_risk() {
    let m = market();
    let repo = ex_div_trade(d(2026, 6, 29), d(2026, 9, 1), CouponTreatment::Classic, &m)
        .with_interest_dates(vec![d(2026, 8, 9)])
        .expect("split inside ex period");
    let loan = SecuritiesLoan::new(repo, 0.004, helixrs::LoanCollateral::Securities).expect("loan");
    let expected = with_view(&loan.loan, &m, |view| {
        let carry = loan.loan.repo_curve_of(view).expect("financing");
        let mut pv = 0.0;
        for (mut day, end, _) in loan.loan.interest_periods() {
            let mut fee = 0.0;
            while day < end {
                let price = forward_price_with(
                    &loan.loan.collateral,
                    day.max(as_of()),
                    &view.disc,
                    carry,
                    PriceBasis::Dirty,
                )
                .expect("daily reprice");
                fee += price / 360.0;
                day = day.tomorrow().expect("next day");
            }
            pv += fee * view.disc.discount(end).expect("payment");
        }
        pv * loan.fee_sign() * loan.fee * NOMINAL / 100.0
    });
    assert!((npv(&loan, &m) - expected).abs() < 1e-9);
    let factors = loan.risk_factors().expect("factors");
    for i in 0..m.parameter_count() {
        let seeded = m.lift_seeded::<FirstOrderForward<f64>>(i).expect("seed");
        let lifted = m.view(&seeded).expect("lift");
        let derivative = loan
            .npv(&lifted.resolve(&factors).expect("resolve"))
            .expect("loan")
            .first_derivative();
        let bump = |h: f64| {
            let mut x = m.lift::<f64>();
            x.parameters_mut()[i] += h;
            let v = m.view(&x).expect("bump");
            loan.npv(&v.resolve(&factors).expect("resolve"))
                .expect("loan")
        };
        for h in [1e-5, 5e-6] {
            let diff = (bump(h) - bump(-h)) / (2.0 * h);
            assert!(
                (derivative - diff).abs() < 1e-6 * derivative.abs().max(1.0),
                "input {i}: {derivative} vs {diff}"
            );
        }
    }
}

#[test]
fn direct_repo_requires_discount_and_honours_composed_financing() {
    let repo = reverse(as_of(), d(2026, 8, 1), 0.02).financed_on(ISIN);
    let trade = AnyInstrument::Repo(Box::new(repo.clone()));
    let missing = MarketContext::new(as_of()).with_repo_curve(ISIN, Arc::new(flat(0.03)));
    assert!(matches!(
        trade.npv(&missing),
        Err(PricingError::MissingCurve { .. })
    ));
    let m = market();
    assert_eq!(trade.npv(&m).expect("composed"), npv(&repo, &m));
}

#[test]
fn repo_balances_separate_the_opening_exchange_and_security_mark() {
    use helixrs::RepoValuation::{Accrual, NetCash, OutstandingCash};
    let m = market();
    let end = d(2026, 9, 30);
    let collateral = NOMINAL * spot_dirty(&m) / 100.0;
    for start in [d(2026, 6, 30), as_of(), d(2026, 7, 2)] {
        let repo = reverse(start, end, 0.036);
        let redemption = far(&repo, &m) * repo_df(&repo, &m, end);
        let opening = if start >= as_of() {
            NOMINAL * repo_df(&repo, &m, start)
        } else {
            0.0
        };
        let balance = if start < as_of() {
            NOMINAL * 1.0001
        } else {
            NOMINAL
        };
        for (mode, cash) in [
            (NetCash, redemption - opening),
            (OutstandingCash, redemption),
            (Accrual, balance),
        ] {
            for include in [false, true] {
                let result = repo.clone().with_valuation(mode, include);
                if include && mode == NetCash {
                    assert!(result.is_err());
                    continue;
                }
                let mut trade = result.expect("valid mode");
                let expected = cash - if include { collateral } else { 0.0 };
                assert!((npv(&trade, &m) - expected).abs() < 1e-6);
                assert!((trade.package_value(&m).expect("package") - npv(&repo, &m)).abs() < 1e-6);
                trade.terms.side = RepoSide::Repo;
                assert!((npv(&trade, &m) + expected).abs() < 1e-6);
            }
        }
    }
}

#[test]
fn accrual_resets_on_paid_interest_and_needs_no_repo_curve() {
    use helixrs::RepoValuation;
    let m = MarketContext::new(as_of())
        .with_discount(CollateralSpec::from(usd()), Arc::new(flat(0.042)));
    for (payment, days) in [(d(2026, 6, 29), 2.0), (as_of(), 0.0), (d(2026, 7, 2), 30.0)] {
        let trade = reverse(d(2026, 6, 1), d(2026, 9, 30), 0.036)
            .with_interest_dates(vec![payment])
            .expect("schedule")
            .with_valuation(RepoValuation::Accrual, false)
            .expect("balance");
        let expected = NOMINAL * (1.0 + 0.036 * days / 360.0);
        assert!((npv(&trade, &m) - expected).abs() < 1e-6);
        assert_eq!(trade.margin(&m).expect("margin").exposure, npv(&trade, &m));
    }
}

#[test]
fn balance_security_risk_matches_discount_bumps() {
    use helixrs::RepoValuation;
    let curves = |z| {
        MarketContext::new(as_of())
            .with_discount(CollateralSpec::from(usd()), Arc::new(flat(z)))
            .with_repo_curve(ISIN, Arc::new(flat(0.03)))
    };
    for mode in [RepoValuation::OutstandingCash, RepoValuation::Accrual] {
        let trade = reverse(as_of(), d(2026, 9, 30), 0.035)
            .financed_on(ISIN)
            .with_valuation(mode, true)
            .expect("balance");
        let book = Book::new()
            .with(Trade::new(
                "REPO",
                AnyInstrument::Repo(Box::new(trade.clone())),
                1.0,
            ))
            .reporting_in(usd());
        let (_, risk) = book.risk_on(&curves(0.04)).expect("risks");
        assert_eq!(
            risk.total_on(RiskAxis::Repo) == 0.0,
            mode == RepoValuation::Accrual
        );
        let aad = risk
            .entries()
            .iter()
            .filter(|e| e.id.curve() == Some(&usd_discount()))
            .map(|e| {
                let t = DayCountFraction::Act365Fixed
                    .year_fraction(as_of(), e.id.date().expect("pillar"));
                -t * e.value
            })
            .sum::<f64>()
            * 1e-4;
        for h in [1e-6, 5e-7] {
            let bump = (npv(&trade, &curves(0.04 + h)) - npv(&trade, &curves(0.04 - h)))
                / (2.0 * h)
                * 1e-4;
            assert!(
                (aad - bump).abs() < 1e-5,
                "{mode:?} USD/bp: {aad} vs {bump}"
            );
        }
    }
}

#[test]
fn repo_book_choices_preserve_trade_overrides_and_cash_between_closes() {
    use helixrs::{CarryRollLeg, Horizon, QuoteSheet, RepoValuation};
    let start = as_of();
    let end = d(2026, 9, 30);
    let held = reverse(start, end, 0.036);
    let instrument = Arc::new(AnyInstrument::Repo(Box::new(held.clone())));
    let mtm = Book::new().add("held", instrument.clone(), 1.0);
    let balance = mtm.clone().with_repo_valuation(RepoValuation::Accrual);
    let explicit = held
        .clone()
        .with_valuation(RepoValuation::NetCash, false)
        .expect("mode");
    let mixed = balance
        .clone()
        .add("explicit", AnyInstrument::Repo(Box::new(explicit)), 1.0);
    let m = market();
    assert_eq!(mtm.npv_on(&m).unwrap(), npv(&held, &m));
    assert_eq!(balance.npv_on(&m).unwrap(), NOMINAL);
    assert!((mixed.npv_on(&m).unwrap() - NOMINAL - npv(&held, &m)).abs() < 1e-6);
    let sheet = QuoteSheet::from_rows(["1Y", "2Y", "5Y", "10Y"].map(|t| ("USD-SOFR-OIS", t, 0.04)))
        .unwrap();
    let market = MarketContext::new(start)
        .with_recipe_quotes(CollateralSpec::from(usd()), &sheet)
        .unwrap();
    let report = balance
        .attach_market(market)
        .carry_roll(Horizon::Date(end), 0.0)
        .expect("carry");
    // The manufactured August coupon does not enter financing P&L.
    let interest = NOMINAL * 0.036 * 91.0 / 360.0;
    assert!((report.amount(CarryRollLeg::Cash) - NOMINAL - interest).abs() < 1e-6);
    assert!((report.amount(CarryRollLeg::Total) - interest).abs() < 1e-6);
}

#[test]
fn a_haircut_sizes_cash_or_face_on_both_sides() {
    let ratio = RepoTerms::resolve_margin_ratio(None, Some(0.10)).unwrap();
    for side in [RepoSide::Repo, RepoSide::ReverseRepo] {
        let mut t = terms(side, as_of(), d(2026, 8, 3), RepoRate::Fixed(0.04));
        t.margin_ratio = ratio;
        let from_face = Repo::new(
            t.clone(),
            bond(),
            helixrs::RepoAmount::Nominal(NOMINAL),
            101.5,
        )
        .unwrap();
        let cash = NOMINAL * 1.015 * 0.90;
        assert!((from_face.cash - cash).abs() < 1e-7);
        assert!((from_face.haircut() - 0.10).abs() < 1e-15);
        let from_cash = Repo::new(t, bond(), helixrs::RepoAmount::Cash(cash), 101.5).unwrap();
        assert!((from_cash.face - NOMINAL).abs() < 1e-7);
    }
}

#[test]
fn margin_quotes_are_exclusive_and_finite() {
    assert_eq!(RepoTerms::resolve_margin_ratio(None, None).unwrap(), 1.0);
    assert_eq!(
        RepoTerms::resolve_margin_ratio(None, Some(0.)).unwrap(),
        1.0
    );
    assert_eq!(
        RepoTerms::resolve_margin_ratio(Some(1.02), None).unwrap(),
        1.02
    );
    assert!(RepoTerms::resolve_margin_ratio(Some(1.0), Some(0.0)).is_err());
    for h in [-0.01, 1.0, 2.0, f64::INFINITY, f64::NAN] {
        assert!(RepoTerms::resolve_margin_ratio(None, Some(h)).is_err());
    }
}

#[test]
fn repo_cash_call_survives_substitution_and_unwinds_on_repayment() {
    use helixrs::{RepoVariationMargin, repo_margin_call, substitute_repo_collateral};
    let end = d(2026, 9, 30);
    let repo = reverse(as_of(), end, 0.036)
        .with_interest_dates(vec![d(2026, 8, 3)])
        .expect("interim payment");
    let original = AnyInstrument::Repo(Box::new(repo));
    let m = market();
    let vm = RepoVariationMargin {
        balance: 50_000.0,
        pending: 20_000.0,
        threshold: 10_000.0,
        minimum_transfer: 5_000.0,
    };
    let call = repo_margin_call(&original, &m, Some(99.0), vm).expect("call");
    assert_eq!(call.transfer, 20_000.0);
    assert_eq!(call.projected_balance, 90_000.0);
    let updated =
        substitute_repo_collateral(&original, bond(), NOMINAL / 2.0, None).expect("substitute");
    assert_eq!(updated.npv(&m).unwrap(), original.npv(&m).unwrap());
    let settled = RepoVariationMargin {
        balance: call.projected_balance,
        pending: 0.0,
        ..vm
    };
    let next = repo_margin_call(&updated, &m, Some(100.0), settled).expect("revalue");
    assert_eq!(next.transfer, 4_900_000.0);
    let close =
        repo_margin_call(&updated, &MarketContext::new(end), None, settled).expect("release");
    assert_eq!(close.transfer, -90_000.0);
    assert_eq!(close.projected_balance, 0.0);
}

#[test]
fn a_loan_returned_ex_dividend_reports_the_future_coupon_for_both_collateral_types() {
    let m = market();
    let repo = ex_div_trade(as_of(), d(2026, 8, 10), CouponTreatment::Classic, &m);
    for cash in [false, true] {
        let loan = SecuritiesLoan::new(
            repo.clone(),
            0.003,
            if cash {
                helixrs::LoanCollateral::Cash
            } else {
                helixrs::LoanCollateral::Securities
            },
        )
        .unwrap();
        let trade = AnyInstrument::SecuritiesLoan(Box::new(loan));
        let rows = trade.cashflow_records(&m).unwrap();
        let kinds = rows["kind"].text().unwrap();
        let i = kinds.len() - 1;
        assert_eq!(kinds[i], "ManufacturedCoupon");
        assert_eq!(
            rows["payment_date"].dates().unwrap()[i],
            Some(d(2026, 8, 15))
        );
        assert_eq!(rows["direction"].text().unwrap()[i], "Informational");
        let pv = rows["pv"].numbers().unwrap();
        assert!(pv[i].is_nan());
        assert!((pv[..i].iter().sum::<f64>() - trade.npv(&m).unwrap()).abs() < 1e-7);
    }
}
