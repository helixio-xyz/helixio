//! A rate future's convexity modelled under Hull–White.
//!
//! The futures rate follows from the forward by
//! `1 + τF_fut = (1 + τF_fwd)·e^Λ` on the currency's Hull–White parameters,
//! which are lifted inputs with risk rows; no volatility is no adjustment.
//!
//! An overnight contract under the same builder: a compounded one (SR3) by
//! Mercurio's in-arrears expectation `1 + τF_fut = (1 + τF_strip)·e^Λ`, `Λ`
//! the term exponent over `[s, E]` plus the variance the period accrues while
//! it fixes; an averaged one (SR1) print by print with the term exponent.
//! No outside figure pins the model convexity, so the exponent
//! is tied to an independent quadrature of the model's covariance kernel, the
//! Ho–Lee limit, and the term exponent as its forward part.

use crate::common::{d, eur, usd, valuation};
use std::sync::Arc;

use helixrs::statics::templates::{AnyTemplate, registry};
use helixrs::{
    AnyCoupon, Book, CollateralSpec, Curve, DayCountFraction, MarketContext, PiecewiseDiscount,
    Priceable, PricingRiskFactors, RateFuture, Trade, YieldCurve,
    hull_white_compounded_convexity_exponent, hull_white_convexity_exponent,
    hull_white_mean_reversion_label, hull_white_sigma_label,
};
use jiff::civil::Date;

fn curve(zero: f64) -> Arc<Curve> {
    let pillars: Vec<(Date, f64)> = [d(2027, 1, 4), d(2033, 1, 6)]
        .into_iter()
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
            (date, (-zero * t).exp())
        })
        .collect();
    Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &pillars).expect("a curve"),
    ))
}
fn market(sigma: f64, a: f64) -> MarketContext {
    MarketContext::new(valuation())
        .with_discount(CollateralSpec::Currency(eur()), curve(0.024))
        .with_projection("EUR-EURIBOR-3M", curve(0.027))
        .with_pinned_input(hull_white_mean_reversion_label(eur()), a)
        .with_pinned_input(hull_white_sigma_label(eur()), sigma)
}
/// The ICE 3M EURIBOR contract two years out.
fn future() -> RateFuture {
    let AnyTemplate::Future(t) = registry::lookup("EUR-EURIBOR-3M-FUT").expect("registered") else {
        panic!("a future template")
    };
    RateFuture::from_template(&t, d(2028, 1, 3), 10.0, 97.0)
}
fn rate(f: &RateFuture, m: &MarketContext) -> f64 {
    let lifted = m.lift::<f64>();
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&f.risk_factors().expect("declares"))
        .expect("resolves");
    let trade = helixrs::AnyInstrument::RateFuture(f.clone());
    let rate = f.par_rate(&resolved).expect("a futures rate");
    assert_eq!(trade.par_rate(m).expect("direct rate"), rate);
    assert_eq!(
        trade.npv(m).expect("direct value"),
        f.npv(&resolved).expect("resolved value")
    );
    rate
}

#[test]
fn the_futures_rate_is_the_forward_grown_by_the_convexity() {
    let (sigma, a) = (0.01, 0.03);
    let m = market(sigma, a);
    let stated = future();
    let modelled = future().with_hull_white_convexity();
    let (forward, futures) = (rate(&stated, &m), rate(&modelled, &m));
    let tau = stated
        .day_count
        .year_fraction(stated.accrual_start, stated.accrual_end);
    let years = |date| DayCountFraction::Act365Fixed.year_fraction(valuation(), date);
    let growth = hull_white_convexity_exponent(
        years(stated.accrual_start),
        years(stated.accrual_end),
        sigma,
        a,
    )
    .exp();
    assert!(futures > forward, "{futures} {forward}");
    assert!(
        ((1.0 + tau * futures) - (1.0 + tau * forward) * growth).abs() < 1e-15,
        "{futures} {forward} {growth}"
    );
    // No volatility: the forward.
    assert!((rate(&modelled, &market(0.0, a)) - forward).abs() < 1e-15);
    // A vanishing mean reversion takes the limit smoothly.
    let near = rate(&modelled, &market(sigma, 1e-12));
    let small = rate(&modelled, &market(sigma, 1e-6));
    assert!((near - small).abs() < 1e-9, "{near} {small}");
}

#[test]
fn the_hull_white_inputs_carry_rows() {
    let m = market(0.01, 0.03);
    let modelled = helixrs::AnyInstrument::RateFuture(future().with_hull_white_convexity());
    let (_, risk) = Book::new()
        .with(Trade::new("F", modelled.clone(), 1.0))
        .risk_on(&m)
        .expect("values and risks");
    let row = |label: String| {
        risk.entries()
            .iter()
            .find(|e| e.id.to_string() == format!("exogenous {label}"))
            .map(|e| e.value)
    };
    let sigma_row = row(hull_white_sigma_label(eur())).expect("a sigma row");
    let value = |sigma: f64| {
        let m = market(sigma, 0.03);
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        Book::new()
            .with(Trade::new("F", modelled.clone(), 1.0))
            .npv_with(&view)
            .expect("a value")
    };
    let bump = (value(0.01 + 1e-6) - value(0.01 - 1e-6)) / 2e-6;
    assert!(
        (sigma_row - bump).abs() < 1e-5 * bump.abs().max(1.0),
        "{sigma_row} {bump}"
    );
    assert!(row(hull_white_mean_reversion_label(eur())).is_some());
}

// --- overnight contracts ---------------------------------------------------------

/// A USD market on one 3.8% zero curve, with Hull–White parameters and
/// `fixings`.
fn usd_market(asof: Date, sigma: f64, a: f64, fixings: helixrs::FixingStore) -> MarketContext {
    let pillars: Vec<(Date, f64)> = [d(2026, 7, 1), d(2027, 1, 4), d(2033, 1, 6)]
        .into_iter()
        .filter(|date| *date > asof)
        .map(|date| {
            let t = DayCountFraction::Act365Fixed.year_fraction(asof, date);
            (date, (-0.038 * t).exp())
        })
        .collect();
    let c = Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(asof, &pillars).expect("a curve"),
    ));
    MarketContext::new(asof)
        .with_discount(CollateralSpec::Currency(usd()), c.clone())
        .with_projection("USD-SOFR", c)
        .with_pinned_input(hull_white_mean_reversion_label(usd()), a)
        .with_pinned_input(hull_white_sigma_label(usd()), sigma)
        .with_fixings(fixings)
}

fn listed(code: &str, year: i32, month: u32) -> RateFuture {
    let AnyTemplate::Future(t) = registry::lookup(code).expect("registered") else {
        panic!("a future template")
    };
    RateFuture::for_contract(&t, year, month, 1.0, 96.0).expect("a listed month")
}

/// Every print of `future` dated before `asof` — the ones `fixings_needed`
/// reports — and, with `through`, the as-of day's own print too, which the
/// report leaves out because a valuation reads it when published and projects
/// it otherwise.
fn printed(future: &RateFuture, asof: Date, through: bool) -> helixrs::FixingStore {
    let product = helixrs::AnyInstrument::RateFuture(future.clone());
    let mut rows: Vec<(String, Date)> = product.fixings_needed(asof);
    if through
        && let Some(helixrs::AnyCoupon::Overnight(strip)) = &future.overnight
        && strip.observations.iter().any(|o| o.start == asof)
    {
        rows.push((strip.index.clone(), asof));
    }
    let observations: Vec<(&str, Date, f64)> = rows
        .iter()
        .map(|(i, date)| (i.as_str(), *date, 0.04))
        .collect();
    helixrs::FixingStore::from_observations(&observations).expect("well formed")
}

/// `n` Gauss–Legendre nodes and weights on `[lo, hi]`, by Newton on the
/// Legendre recurrence.
fn gauss_legendre(n: u32, lo: f64, hi: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let m = f64::from(n);
    for i in 1..=n {
        let mut x = (std::f64::consts::PI * (f64::from(i) - 0.25) / (m + 0.5)).cos();
        let mut derivative = 0.0;
        for _ in 0..100 {
            let (mut p0, mut p1) = (1.0, x);
            for k in 2..=n {
                let k = f64::from(k);
                let p2 = ((2.0 * k - 1.0) * x * p1 - (k - 1.0) * p0) / k;
                p0 = p1;
                p1 = p2;
            }
            derivative = m * (x * p1 - p0) / (x * x - 1.0);
            let step = p1 / derivative;
            x -= step;
            if step.abs() < 1e-16 {
                break;
            }
        }
        let w = 2.0 / ((1.0 - x * x) * derivative * derivative);
        out.push((
            0.5 * (hi - lo) * x + f64::midpoint(hi, lo),
            0.5 * (hi - lo) * w,
        ));
    }
    out
}

/// `Var ∫ₛᴱ x + Cov(∫₀ˢ x, ∫ₛᴱ x)` integrated from the Hull–White factor's
/// covariance kernel `Cov(x(u), x(v)) = σ²e^{−a(v−u)}(1 − e^{−2au})/(2a)`,
/// `u ≤ v` — the model's own statement, not the closed form's.
fn quadrature_exponent(s: f64, e: f64, sigma: f64, a: f64) -> f64 {
    let kernel = |u: f64, v: f64| {
        let (lo, hi) = (u.min(v), u.max(v));
        sigma * sigma * (-a * (hi - lo)).exp() * (1.0 - (-2.0 * a * lo).exp()) / (2.0 * a)
    };
    let n = 40;
    // The variance: twice the triangle u ≤ v over [s, E]², nested so the
    // kink on the diagonal sits on a panel edge.
    let variance: f64 = gauss_legendre(n, s, e)
        .into_iter()
        .map(|(v, wv)| {
            let inner: f64 = gauss_legendre(n, s, v)
                .into_iter()
                .map(|(u, wu)| wu * kernel(u, v))
                .sum();
            2.0 * wv * inner
        })
        .sum();
    let covariance: f64 = if s > 0.0 {
        gauss_legendre(n, 0.0, s)
            .into_iter()
            .flat_map(|(u, wu)| {
                gauss_legendre(n, s, e)
                    .into_iter()
                    .map(move |(v, wv)| wu * wv * kernel(u, v))
            })
            .sum()
    } else {
        0.0
    };
    variance + covariance
}

/// The compounded exponent is the model's expectation
/// — an independent quadrature of the covariance kernel to 1e-14 (1e-6 bp is
/// 1e-10 in rate) — its forward part is the term exponent, the rest is the
/// in-period variance, and `a → 0` is Ho–Lee's `σ²(τ²s + τs²/2 + τ³/3)`.
#[test]
fn the_compounded_exponent_is_the_models_expectation() {
    let sigma = 0.01;
    for (s, e, a) in [
        (2.0, 2.25, 0.03),
        (0.5, 0.75, 0.03),
        (0.0, 0.25, 0.03),
        (5.0, 5.25, 0.8),
        (1.0, 1.0833, -0.02),
        (3.0, 3.25, 2.5),
    ] {
        let closed = hull_white_compounded_convexity_exponent(s, e, sigma, a);
        let integrated = quadrature_exponent(s, e, sigma, a);
        assert!(
            (closed - integrated).abs() < 1e-14,
            "({s}, {e}, {a}): {closed} vs {integrated}"
        );
        // The forward part is the term contract's exponent; the rest is
        // σ²∫₀^τ B(θ)² dθ.
        let in_period: f64 = gauss_legendre(40, 0.0, e - s)
            .into_iter()
            .map(|(theta, w)| w * sigma * sigma * ((1.0 - (-a * theta).exp()) / a).powi(2))
            .sum();
        let forward = hull_white_convexity_exponent(s, e, sigma, a);
        assert!(
            ((closed - forward) - in_period).abs() < 1e-9 * in_period,
            "({s}, {e}, {a}): {} vs {in_period}",
            closed - forward
        );
    }
    // Ho–Lee, and continuity into it.
    let (s, e) = (2.0_f64, 2.25_f64);
    let tau = e - s;
    let ho_lee = sigma * sigma * (tau * tau * s + tau * s * s / 2.0 + tau.powi(3) / 3.0);
    let limit = hull_white_compounded_convexity_exponent(s, e, sigma, 1e-12);
    assert!((limit - ho_lee).abs() < 1e-18, "{limit} vs {ho_lee}");
    // The O(a·s) departure from Ho–Lee, and no jump at the term exponent's
    // switch or the in-period series'.
    let small = hull_white_compounded_convexity_exponent(s, e, sigma, 1e-7);
    assert!(
        (small - ho_lee).abs() < 1e-6 * ho_lee,
        "{small} vs {ho_lee}"
    );
}

fn strip_rate(f: &RateFuture, m: &MarketContext) -> f64 {
    let stated = RateFuture {
        hull_white_convexity: false,
        ..f.clone()
    };
    rate(&stated, m)
}

/// A compounded contract wholly ahead: `(1 + τF_strip)·e^Λ` from its start;
/// the term exponent alone falls short by exactly the in-period part.
#[test]
fn a_compounded_contract_ahead_grows_its_strip_by_the_whole_period() {
    let asof = d(2026, 1, 2);
    let (sigma, a) = (0.01, 0.03);
    let m = usd_market(asof, sigma, a, helixrs::FixingStore::new());
    let sr3 = listed("USD-SOFR-3M-FUT", 2028, 3).with_hull_white_convexity();
    let Some(AnyCoupon::Overnight(strip)) = &sr3.overnight else {
        panic!("a compounded strip")
    };
    let tau = strip.total_tau;
    let years = |date| DayCountFraction::Act365Fixed.year_fraction(asof, date);
    let (s, e) = (years(sr3.accrual_start), years(sr3.accrual_end));
    let (forward, futures) = (strip_rate(&sr3, &m), rate(&sr3, &m));
    let growth = hull_white_compounded_convexity_exponent(s, e, sigma, a).exp();
    let expected = ((1.0 + tau * forward) * growth - 1.0) / tau;
    assert!(
        (futures - expected).abs() < 1e-15,
        "{futures} vs {expected}"
    );
    let term_only =
        ((1.0 + tau * forward) * hull_white_convexity_exponent(s, e, sigma, a).exp() - 1.0) / tau;
    assert!(futures > term_only && term_only > forward);
    // About 2.5bp of forward-looking convexity two years out, and 0.02bp
    // accrued inside the period.
    assert!(
        (2e-4..3e-4).contains(&(futures - forward)),
        "{}",
        futures - forward
    );
    assert!(
        (1e-6..3e-6).contains(&(futures - term_only)),
        "{}",
        futures - term_only
    );
    // No volatility, the strip.
    let flat = usd_market(asof, 0.0, a, helixrs::FixingStore::new());
    assert!((rate(&sr3, &flat) - strip_rate(&sr3, &flat)).abs() < 1e-15);
}

/// The strip compounds day by day; the model integrates. Under Hull–White the
/// daily product `∏ 1/P(tᵢ, tᵢ₊₁)` is lognormal too, and its exact exponent
/// `Σ Λ_term(tᵢ, tᵢ₊₁) + Σ_{i<j} BᵢBⱼ Cov(x(tᵢ), x(tⱼ))` differs from the
/// continuous one by a sliver of the in-period part — the approximation the
/// design records, bounded here.
#[test]
fn the_daily_product_differs_from_the_integral_by_a_sliver() {
    let asof = d(2026, 1, 2);
    let (sigma, a) = (0.01, 0.03);
    let sr3 = listed("USD-SOFR-3M-FUT", 2028, 3);
    let Some(AnyCoupon::Overnight(strip)) = &sr3.overnight else {
        panic!("a compounded strip")
    };
    let years = |date| DayCountFraction::Act365Fixed.year_fraction(asof, date);
    let spans: Vec<(f64, f64)> = strip
        .observations
        .iter()
        .map(|o| (years(o.start), years(o.end)))
        .collect();
    let b = |t: f64, u: f64| (1.0 - (-a * (u - t)).exp()) / a;
    let cov = |ti: f64, tj: f64| {
        sigma * sigma * (-a * (tj - ti)).exp() * (1.0 - (-2.0 * a * ti).exp()) / (2.0 * a)
    };
    let mut exact: f64 = spans
        .iter()
        .map(|&(t, u)| hull_white_convexity_exponent(t, u, sigma, a))
        .sum();
    for (i, &(ti, ui)) in spans.iter().enumerate() {
        for &(tj, uj) in &spans[i + 1..] {
            exact += b(ti, ui) * b(tj, uj) * cov(ti, tj);
        }
    }
    let (s, e) = (years(sr3.accrual_start), years(sr3.accrual_end));
    let continuous = hull_white_compounded_convexity_exponent(s, e, sigma, a);
    let in_period = continuous - hull_white_convexity_exponent(s, e, sigma, a);
    let gap = (continuous - exact).abs();
    // Under 3% of the in-period part: ~1e-8 in Λ, ~4e-4 bp in rate.
    assert!(gap < 0.03 * in_period, "{gap} vs in-period {in_period}");
    assert!(gap / strip.total_tau < 1e-7, "{gap}");
}

/// Inside its period a contract carries only its remaining days' convexity:
/// from today when today has not printed (the term part vanishes, the short
/// rate today being known), from the next business day when it has, and
/// none once every day has printed.
#[test]
fn a_compounded_contract_inside_its_period_carries_only_the_rest() {
    let (sigma, a) = (0.01, 0.03);
    let asof = d(2026, 7, 15);
    let sr3 = listed("USD-SOFR-3M-FUT", 2026, 6).with_hull_white_convexity();
    assert!(sr3.accrual_start < asof && asof < sr3.accrual_end);
    let Some(AnyCoupon::Overnight(strip)) = &sr3.overnight else {
        panic!("a compounded strip")
    };
    let tau = strip.total_tau;
    let years = |date| DayCountFraction::Act365Fixed.year_fraction(asof, date);
    let e = years(sr3.accrual_end);
    let check = |m: &MarketContext, from: Date| {
        let (forward, futures) = (strip_rate(&sr3, m), rate(&sr3, m));
        let exponent = hull_white_compounded_convexity_exponent(years(from), e, sigma, a);
        let expected = ((1.0 + tau * forward) * exponent.exp() - 1.0) / tau;
        assert!(
            (futures - expected).abs() < 1e-15,
            "{futures} vs {expected}"
        );
        assert!(futures > forward);
        exponent
    };
    let today = check(
        &usd_market(asof, sigma, a, printed(&sr3, asof, false)),
        asof,
    );
    let ho_lee_like = sigma * sigma * e.powi(3) / 3.0;
    assert!(
        (today - ho_lee_like).abs() < 0.01 * ho_lee_like,
        "{today}: only the in-period part"
    );
    let next = strip
        .observations
        .iter()
        .find(|o| o.start > asof)
        .expect("a day after today")
        .start;
    check(&usd_market(asof, sigma, a, printed(&sr3, asof, true)), next);

    let done = sr3.accrual_end;
    let all = usd_market(done, sigma, a, printed(&sr3, done, false));
    assert_eq!(rate(&sr3, &all), strip_rate(&sr3, &all));
}

/// An averaged contract adds each unprinted print's term convexity over its
/// own window at the strip's weight; as the prints shrink that is Mercurio's
/// `(1/τ)∫ σ²B(0, u)²/2 du`, which the daily strip meets to its
/// discretisation.
#[test]
fn an_averaged_contract_adds_each_prints_term_convexity() {
    let (sigma, a) = (0.01, 0.03);
    for (asof, month) in [(d(2026, 1, 2), 2028), (d(2026, 7, 15), 2026)] {
        let sr1 = listed("USD-SOFR-1M-FUT", month, 7).with_hull_white_convexity();
        let m = usd_market(asof, sigma, a, printed(&sr1, asof, false));
        let Some(AnyCoupon::MultiReset(strip)) = &sr1.overnight else {
            panic!("an averaged strip")
        };
        let years = |date| DayCountFraction::Act365Fixed.year_fraction(asof, date);
        let owner = m.lift::<f64>();
        let view = m.view(&owner).expect("layout");
        let resolved = view
            .resolve(&sr1.risk_factors().expect("declares"))
            .expect("resolves");
        let c = resolved.projection();
        let added: f64 = strip
            .resets
            .iter()
            .filter(|r| r.fixing_date >= asof)
            .map(|r| {
                let w = r.window;
                let ratio = c.discount(w.start).expect("df") / c.discount(w.end).expect("df");
                let exponent =
                    hull_white_convexity_exponent(years(w.start), years(w.end), sigma, a);
                ratio * exponent.exp_m1() / w.tau * r.tau
            })
            .sum();
        let (forward, futures) = (strip_rate(&sr1, &m), rate(&sr1, &m));
        let expected = forward + added / strip.accrual;
        assert!(
            (futures - expected).abs() < 1e-14,
            "{futures} vs {expected}"
        );
        assert!(futures > forward);

        let s = years(sr1.accrual_start.max(asof));
        let integral: f64 = gauss_legendre(40, s, years(sr1.accrual_end))
            .into_iter()
            .map(|(u, w)| w * sigma * sigma * ((1.0 - (-a * u).exp()) / a).powi(2) / 2.0)
            .sum();
        // The integral keeps each print's drift and drops its own variance,
        // `σ²δ²t` against `σ²δt²/2` — second order in the print's span, but
        // near today, where `t` is a few spans, a visible share of a
        // negligible number (under 1e-4 bp).
        let continuous = integral / strip.accrual;
        assert!(
            ((futures - forward) - continuous).abs() < (0.02 * continuous).max(5e-9),
            "{asof}: {} vs {continuous}",
            futures - forward
        );
    }
}

/// The value of `f` lifted in `SecondOrderForward`, seeded on the currency's sigma.
fn forward_value_on_sigma(
    m: &MarketContext,
    f: &RateFuture,
) -> helixrs::qad::SecondOrderForward<f64> {
    let label = format!("exogenous {}", hull_white_sigma_label(usd()));
    let index = {
        let lifted = m.lift::<f64>();
        let view = m.view(&lifted).expect("layout");
        view.input_ids()
            .iter()
            .position(|id| id.to_string() == label)
            .expect("sigma is lifted")
    };
    let lifted = m
        .lift_seeded::<helixrs::qad::SecondOrderForward<f64>>(index)
        .expect("its own length");
    let view = m.view(&lifted).expect("layout");
    let resolved = view
        .resolve(&f.risk_factors().expect("declares"))
        .expect("resolves");
    f.npv(&resolved).expect("a value")
}

/// First and second order: the sigma and mean-reversion rows are the central
/// bumps, and `SecondOrderForward` seeded on sigma is the second difference, for a
/// compounded and an averaged contract, ahead and inside the period.
#[test]
fn the_overnight_convexity_differentiates() {
    let (sigma, a) = (0.01, 0.03);
    for (code, year, month, asof) in [
        ("USD-SOFR-3M-FUT", 2028, 3, d(2026, 1, 2)),
        ("USD-SOFR-3M-FUT", 2026, 6, d(2026, 7, 15)),
        ("USD-SOFR-1M-FUT", 2028, 7, d(2026, 1, 2)),
        ("USD-SOFR-1M-FUT", 2026, 7, d(2026, 7, 15)),
    ] {
        let f = listed(code, year, month).with_hull_white_convexity();
        let fixings = printed(&f, asof, false);
        let at = |sigma: f64, a: f64| usd_market(asof, sigma, a, fixings.clone());
        let npv = |m: &MarketContext| {
            let lifted = m.lift::<f64>();
            let view = m.view(&lifted).expect("layout");
            let resolved = view
                .resolve(&f.risk_factors().expect("declares"))
                .expect("resolves");
            f.npv(&resolved).expect("a value")
        };
        let product = helixrs::AnyInstrument::RateFuture(f.clone());
        let (_, risk) = Book::new()
            .with(Trade::new("F", product, 1.0))
            .risk_on(&at(sigma, a))
            .expect("values and risks");
        let row = |label: String| {
            risk.entries()
                .iter()
                .find(|e| e.id.to_string() == format!("exogenous {label}"))
                .map(|e| e.value)
                .expect("a row")
        };
        // The value is smooth in both, and a wide step keeps the difference of
        // two near-equal prices clear of rounding: inside the period the
        // sensitivity is a few units on a value of hundreds.
        let h = 1e-3;
        let d_sigma = (npv(&at(sigma + h, a)) - npv(&at(sigma - h, a))) / (2.0 * h);
        let d_a = (npv(&at(sigma, a + h)) - npv(&at(sigma, a - h))) / (2.0 * h);
        let (sigma_row, a_row) = (
            row(hull_white_sigma_label(usd())),
            row(hull_white_mean_reversion_label(usd())),
        );
        assert!(
            (sigma_row - d_sigma).abs() < 2e-6 * d_sigma.abs(),
            "{code} {asof}: sigma {sigma_row} vs {d_sigma}"
        );
        assert!(
            // Plus the difference's rounding floor: inside the period the
            // mean reversion moves the value by parts in 1e6.
            (a_row - d_a).abs() < 1e-5 * d_a.abs() + 2e-6,
            "{code} {asof}: a {a_row} vs {d_a}"
        );
        assert!(
            sigma_row < 0.0,
            "a long position loses as the convexity grows"
        );

        let forward_value = forward_value_on_sigma(&at(sigma, a), &f);
        let base = npv(&at(sigma, a));
        assert_eq!(forward_value.value(), base);
        assert!((forward_value.first_derivative() - sigma_row).abs() < 1e-10 * sigma_row.abs());
        // A second difference divides the value's rounding by the step
        // squared, so no one step serves every case: before the period the
        // curvature is in the millions and a narrow step keeps the truncation
        // down, while inside it the curvature is in the hundreds on a value
        // of hundreds and only a wide step lifts it clear of the rounding.
        // The forward_value is held to whichever of the two reads it better.
        let second_difference =
            |h: f64| (npv(&at(sigma + h, a)) - 2.0 * base + npv(&at(sigma - h, a))) / (h * h);
        let (narrow, wide) = (second_difference(1e-3), second_difference(1e-2));
        let off = |fd: f64| (forward_value.second_derivative() - fd).abs();
        let fd2 = if off(narrow) <= off(wide) {
            narrow
        } else {
            wide
        };
        assert!(
            off(fd2) < 1e-5 * fd2.abs(),
            "{code} {asof}: SecondOrderForward second {} vs {narrow} at a narrow step and {wide} at a wide one",
            forward_value.second_derivative()
        );
    }
}

#[test]
fn direct_future_preserves_missing_curve_and_model_errors() {
    let f = helixrs::AnyInstrument::RateFuture(future().with_hull_white_convexity());
    let missing = MarketContext::new(valuation()).with_projection("EUR-EURIBOR-3M", curve(0.03));
    assert!(matches!(
        f.par_rate(&missing),
        Err(helixrs::PricingError::MissingCurve { .. })
    ));
    let bad = market(0.01, 0.0);
    assert!(matches!(
        f.par_rate(&bad),
        Err(helixrs::PricingError::MalformedDeclaration { .. })
    ));
    let ambiguous = market(0.01, 0.03).with_pinned_input("HW-EUR-SIGMA-2028-01-03", 0.02);
    assert!(matches!(
        f.par_rate(&ambiguous),
        Err(helixrs::PricingError::AmbiguousHullWhiteSigma { .. })
    ));
}
