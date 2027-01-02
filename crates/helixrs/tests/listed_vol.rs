//! Listed option surfaces: fits against known smiles, the arbitrage checks,
//! and Greeks against a payoff integral that shares no code with them.
//! Every chain is synthetic.

use helixrs::{
    ArbitrageKind, DeltaConvention, DeltaQuote, ListedOption, ListedOptionTerms, ListedVolError,
    ListedVolFit, ListedVolFitError, ListedVolSlice, ListedVolSpec, ListedVolSurface, OptionChain,
    OptionKind, OptionQuote, OptionQuoteConvention, RejectionReason, SmileDynamics, SviParameters,
    black76, calibrate_listed_vols,
};
use jiff::{SignedDuration, Timestamp};

const HOUR: f64 = 1.0 / (365.0 * 24.0);

fn at(hours: f64) -> Timestamp {
    let start: Timestamp = "2026-12-28T08:00:00Z".parse().unwrap();
    start + SignedDuration::from_secs_f64(hours * 3600.0)
}

fn svi(a: f64, b: f64, rho: f64, m: f64, sigma: f64) -> SviParameters {
    SviParameters::new(a, b, rho, m, sigma).unwrap()
}

/// A smile whose shape scales with the time left: `vol` at the money.
fn smile(vol: f64, hours: f64) -> SviParameters {
    let w = vol * vol * hours * HOUR;
    let s = w.sqrt();
    // At k = 0 the bracket is 0.06 + √(0.04 + 1) with this centre and bend.
    let (b, rho, m, sigma) = (0.35 * s, -0.3, 0.2 * s, s);
    let bracket = -rho * 0.2 + 1.04_f64.sqrt();
    svi(w - b * s * bracket, b, rho, m, sigma)
}

fn slice(hours: f64, forward: f64, discount: f64, svi: SviParameters) -> ListedVolSlice {
    ListedVolSlice {
        expiry: at(hours),
        time: at(0.0),
        forward,
        discount,
        quote_convention: OptionQuoteConvention::Vol,
        svi,
    }
}

fn surface(slices: Vec<ListedVolSlice>) -> ListedVolSurface {
    ListedVolSurface::new("BTC", "USDC", DeltaConvention::Fwd, slices).unwrap()
}

fn desk() -> ListedVolSurface {
    surface(vec![
        slice(24.0, 100_000.0, 0.9999, smile(0.50, 24.0)),
        slice(168.0, 100_200.0, 0.999, smile(0.55, 168.0)),
        slice(720.0, 101_000.0, 0.996, smile(0.60, 720.0)),
    ])
}

fn option(strike: f64, kind: OptionKind, hours: f64) -> ListedOption {
    ListedOption::new(ListedOptionTerms {
        underlying: "BTC".to_owned(),
        quote: "USDC".to_owned(),
        strike,
        expiry: at(hours),
        kind,
        multiplier: 1.0,
    })
    .unwrap()
}

/// Out-of-the-money quotes read off `slice`, spaced in standard deviations.
fn chain(slice: &ListedVolSlice, convention: OptionQuoteConvention) -> OptionChain {
    let years = slice.expiry.duration_since(slice.time).as_secs_f64() / (365.0 * 86_400.0);
    let deviation = slice.svi.total_variance(0.0).sqrt();
    let quotes = (-10..=10)
        .map(|i| {
            let k = 0.25 * f64::from(i) * deviation;
            let strike = slice.forward * k.exp();
            let kind = if i < 0 {
                OptionKind::Put
            } else {
                OptionKind::Call
            };
            let vol = (slice.svi.total_variance(k) / years).sqrt();
            let premium =
                slice.discount * black76(slice.forward, strike, vol, years, kind).unwrap();
            let value = match convention {
                OptionQuoteConvention::Vol => vol,
                OptionQuoteConvention::Premium => premium,
            };
            OptionQuote {
                strike,
                kind,
                value,
                weight: 1.0,
            }
        })
        .collect();
    OptionChain {
        expiry: slice.expiry,
        time: slice.time,
        forward: slice.forward,
        discount: slice.discount,
        quote_convention: convention,
        quotes,
    }
}

fn fit(chains: &[OptionChain]) -> ListedVolFit {
    let spec = ListedVolSpec::default();
    calibrate_listed_vols("BTC", "USDC", DeltaConvention::Fwd, chains, &spec).unwrap()
}

#[test]
fn a_dated_premium_chain_reprices_and_lists_what_it_rejected() {
    let market = desk();
    let mut chains: Vec<OptionChain> = market
        .slices()
        .iter()
        .map(|s| chain(s, OptionQuoteConvention::Premium))
        .collect();
    let quote = |strike, kind, value| OptionQuote {
        strike,
        kind,
        value,
        weight: 1.0,
    };
    let repeated = chains[0].quotes[12];
    let atm = chains[0].quotes[10];
    let bad = [
        (
            quote(-1.0, OptionKind::Call, 5.0),
            RejectionReason::InvalidStrike,
        ),
        (
            quote(9e4, OptionKind::Call, f64::NAN),
            RejectionReason::InvalidValue,
        ),
        (repeated, RejectionReason::Duplicate),
        (
            quote(9e4, OptionKind::Call, 1.0),
            RejectionReason::NoImpliedVol,
        ),
        (
            quote(repeated.strike, OptionKind::Put, 6_000.0),
            RejectionReason::InTheMoney,
        ),
    ];
    chains[0].quotes.extend(bad.iter().map(|b| b.0));
    // The order the expiries arrive in does not matter.
    chains.reverse();
    let fitted = fit(&chains);

    let reasons: Vec<RejectionReason> = fitted.rejected.iter().map(|r| r.reason).collect();
    assert_eq!(reasons, bad.map(|b| b.1));
    assert!(fitted.rejected.iter().all(|r| r.expiry == at(24.0)));
    assert_eq!(fitted.residuals.len(), 63);

    // Reprice each quote through the public contract, not the residuals.
    for chain in &chains {
        for q in &chain.quotes[..21] {
            let hours = chain.expiry.duration_since(at(0.0)).as_secs_f64() / 3600.0;
            let contract = option(q.strike, q.kind, hours);
            let market = fitted.svi.option_market(&contract, chain.time).unwrap();
            let price = contract.model_price(&market, chain.time).unwrap();
            assert!((price - q.value).abs() < 1e-3, "{price} {}", q.value);
        }
    }
    for r in &fitted.residuals {
        assert!(r.svi_error.abs() < 1e-6, "{r:?}");
        assert!(r.svi_premium_error.abs() < 1e-3, "{r:?}");
    }
    assert!(fitted.svi_fits.iter().all(|f| f.accepted));
    // SSVI has fewer parameters, so it cannot do better.
    for (free, tied) in fitted.svi_fits.iter().zip(&fitted.ssvi_fits) {
        assert!(tied.rms_error >= free.rms_error);
        assert!(tied.max_error < 0.05, "{tied:?}");
    }
    assert_eq!(fitted.svi.arbitrage(), []);
    assert_eq!(fitted.ssvi.arbitrage(), []);
    assert_eq!(fitted.quote_arbitrage, []);

    let kept = &fitted.svi.slices()[0];
    assert_eq!((kept.forward, kept.discount), (100_000.0, 0.9999));
    assert_eq!((kept.time, kept.expiry), (at(0.0), at(24.0)));
    assert_eq!(kept.quote_convention, OptionQuoteConvention::Premium);
    assert_eq!(atm.kind, OptionKind::Call);
}

#[test]
fn an_ssvi_market_is_recovered_by_both_fits() {
    let (rho, eta, gamma) = (-0.4_f64, 0.9_f64, 0.4_f64);
    let slices = [(24.0, 0.5), (168.0, 0.55), (720.0, 0.6)].map(|(hours, vol): (f64, f64)| {
        let theta = vol * vol * hours * HOUR;
        let phi = eta * theta.powf(-gamma) * (1.0 + theta).powf(gamma - 1.0);
        let spread = 1.0 - rho * rho;
        let svi = svi(
            0.5 * theta * spread,
            0.5 * theta * phi,
            rho,
            -rho / phi,
            spread.sqrt() / phi,
        );
        slice(hours, 100_000.0, 1.0, svi)
    });
    let fitted = fit(&slices.map(|s| chain(&s, OptionQuoteConvention::Vol)));
    let found = fitted.ssvi_parameters;
    assert!((found.rho - rho).abs() < 1e-4, "{found:?}");
    assert!((found.eta - eta).abs() < 1e-3, "{found:?}");
    assert!((found.gamma - gamma).abs() < 1e-3, "{found:?}");
    assert!(fitted.ssvi_fits.iter().all(|f| f.max_error < 1e-6));
    assert!(fitted.svi_fits.iter().all(|f| f.max_error < 1e-6));
}

#[test]
fn flat_and_noisy_chains_fit_inside_the_bounds() {
    let mut flat = chain(&desk().slices()[0], OptionQuoteConvention::Vol);
    for q in &mut flat.quotes {
        q.value = 0.5;
    }
    let fitted = fit(std::slice::from_ref(&flat));
    assert!(fitted.svi_fits[0].max_error < 1e-4, "{:?}", fitted.svi_fits);
    assert!(
        fitted.ssvi_fits[0].max_error < 1e-3,
        "{:?}",
        fitted.ssvi_fits
    );

    // An alternating error of one point cannot be fitted by a smooth smile.
    for (i, q) in flat.quotes.iter_mut().enumerate() {
        q.value += if i % 2 == 0 { 0.01 } else { -0.01 };
    }
    let noisy = fit(&[flat]);
    let rms = noisy.svi_fits[0].rms_error;
    assert!(rms > 0.005 && rms < 0.0105, "{rms}");
    assert!(!noisy.svi_fits[0].accepted);
    assert_eq!(noisy.quote_arbitrage.len(), 1, "the quotes are not convex");
    assert_eq!(noisy.quote_arbitrage[0].kind, ArbitrageKind::Butterfly);
}

/// Axel Vogt's smile, published by Gatheral and Jacquier as a raw SVI fit that
/// respects the wing bound and still has a negative density.
#[test]
fn a_butterfly_violation_is_flagged() {
    let vogt = svi(-0.0410, 0.1331, 0.3060, 0.3586, 0.4153);
    let mut quotes = chain(
        &slice(8_760.0, 100.0, 1.0, vogt),
        OptionQuoteConvention::Vol,
    );
    quotes.quotes = (-15..=15)
        .map(|i| {
            let k = 0.1 * f64::from(i);
            OptionQuote {
                strike: 100.0 * k.exp(),
                kind: OptionKind::Call,
                value: vogt.total_variance(k).sqrt(),
                weight: 1.0,
            }
        })
        .collect();
    let fitted = fit(&[quotes]);
    let found = fitted.svi.arbitrage();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, ArbitrageKind::Butterfly);
    assert!(found[0].amount < -0.01 && found[0].strike > 100.0);
    // The quotes show it too, and the constrained surface does not.
    assert_eq!(fitted.quote_arbitrage.len(), 1);
    assert_eq!(fitted.ssvi.arbitrage(), []);
    assert!(fitted.ssvi_fits[0].rms_error > fitted.svi_fits[0].rms_error);

    // The density from second differences of prices agrees on where.
    let call = |k: f64| {
        black76(
            100.0,
            k,
            vogt.total_variance((k / 100.0).ln()).sqrt(),
            1.0,
            OptionKind::Call,
        )
        .unwrap()
    };
    let (k, h) = (found[0].strike, 0.05);
    assert!(call(k - h) - 2.0 * call(k) + call(k + h) < 0.0);
}

#[test]
fn a_calendar_violation_is_flagged() {
    let slices = [
        slice(168.0, 100_000.0, 1.0, smile(0.90, 168.0)),
        slice(336.0, 100_000.0, 1.0, smile(0.50, 336.0)),
    ];
    let fitted = fit(&slices.map(|s| chain(&s, OptionQuoteConvention::Vol)));
    let found = fitted.svi.arbitrage();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, ArbitrageKind::Calendar);
    assert_eq!(found[0].earlier_expiry, Some(at(168.0)));
    assert_eq!(found[0].expiry, at(336.0));
    assert!(found[0].amount < 0.0);
    assert_eq!(fitted.ssvi.arbitrage(), []);
    assert!(!fitted.ssvi_fits[1].accepted, "SSVI cannot follow the fall");
}

#[test]
fn a_wing_past_lees_bound_is_flagged() {
    let steep = svi(0.05, 1.5, 0.5, 0.0, 0.1);
    let found = surface(vec![slice(8_760.0, 100.0, 1.0, steep)]).arbitrage();
    let wing = found
        .iter()
        .find(|f| f.kind == ArbitrageKind::Wing)
        .unwrap();
    assert!((wing.amount - (2.0 - 2.25)).abs() < 1e-12);
    assert!(wing.log_moneyness > 0.0);
}

#[test]
fn strike_and_delta_views_agree() {
    for convention in [DeltaConvention::Fwd, DeltaConvention::PaFwd] {
        let s = ListedVolSurface::new("BTC", "USDC", convention, desk().slices().to_vec()).unwrap();
        // Listed, between, before and after the listed expiries.
        for hours in [24.0, 100.0, 6.0, 2_000.0] {
            let (expiry, years) = (at(hours), hours * HOUR);
            let forward = s.forward(expiry).unwrap();
            for quote in [
                DeltaQuote::Put(0.05),
                DeltaQuote::Put(0.25),
                DeltaQuote::Call(0.25),
                DeltaQuote::Call(0.05),
            ] {
                let strike = s.strike_at(quote, expiry).unwrap();
                let vol = s.vol(strike, expiry).unwrap();
                let kind = if quote.is_call() {
                    OptionKind::Call
                } else {
                    OptionKind::Put
                };
                let back = helixrs::delta(forward, strike, vol, years, 1.0, convention, kind);
                assert!((back - quote.signed_delta().unwrap()).abs() < 1e-9);
                assert_eq!(strike > forward, quote.is_call());
            }
            // The straddle's deltas cancel.
            let strike = s.strike_at(DeltaQuote::Atm, expiry).unwrap();
            let vol = s.vol(strike, expiry).unwrap();
            let sum: f64 = [OptionKind::Call, OptionKind::Put]
                .iter()
                .map(|&k| helixrs::delta(forward, strike, vol, years, 1.0, convention, k))
                .sum();
            assert!(sum.abs() < 1e-9, "{sum}");
            let (call, put, atm) = (
                s.vol_at(DeltaQuote::Call(0.25), expiry).unwrap(),
                s.vol_at(DeltaQuote::Put(0.25), expiry).unwrap(),
                s.vol_at(DeltaQuote::Atm, expiry).unwrap(),
            );
            let reversal = s.risk_reversal(0.25, expiry).unwrap();
            let fly = s.butterfly(0.25, expiry).unwrap();
            assert!((reversal - (call - put)).abs() < 1e-15 && reversal < 0.0);
            assert!((fly - (f64::midpoint(call, put) - atm)).abs() < 1e-15 && fly > 0.0);
        }
    }
    let spot = ListedVolSurface::new(
        "BTC",
        "USDC",
        DeltaConvention::Spot,
        desk().slices().to_vec(),
    );
    assert!(matches!(spot, Err(ListedVolError::SpotDelta { .. })));
    assert!(matches!(
        desk().strike_at(DeltaQuote::Call(1.0), at(24.0)),
        Err(ListedVolError::InvalidNumber { .. })
    ));
}

#[test]
fn time_interpolation_is_linear_in_variance_and_flat_in_vol_beyond() {
    let s = desk();
    let read = |k: f64, hours: f64| {
        let forward = s.forward(at(hours)).unwrap();
        s.vol(forward * k.exp(), at(hours)).unwrap()
    };
    for k in [-0.3, 0.0, 0.2] {
        let variance = |hours: f64| read(k, hours).powi(2) * hours;
        let middle = f64::midpoint(variance(24.0), variance(168.0));
        assert!((variance(96.0) - middle).abs() < 1e-9 * middle);
        assert!((read(k, 3.0) - read(k, 24.0)).abs() < 1e-12);
        assert!((read(k, 9_000.0) - read(k, 720.0)).abs() < 1e-12);
    }
    assert_eq!(s.forward(at(168.0)).unwrap(), 100_200.0);
    let half = (100_000.0_f64 * 100_200.0).sqrt();
    assert!((s.forward(at(96.0)).unwrap() - half).abs() < 1e-6);
    assert!((s.discount(at(96.0)).unwrap() - (0.9999_f64 * 0.999).sqrt()).abs() < 1e-12);
    // Far wings are linear in total variance, at SVI's own slopes.
    let last = s.slices()[0].svi;
    let slope = last.total_variance(51.0) - last.total_variance(50.0);
    // The bend still adds b·σ²/2·(1/50 − 1/51), about 1e-9.
    assert!((slope - last.b * (1.0 + last.rho)).abs() < 1e-8);

    let table = s.term_structure();
    let atm = table.column("atm_vol").unwrap().numbers().unwrap().to_vec();
    for (vol, known) in atm.iter().zip([0.50, 0.55, 0.60]) {
        assert!((vol - known).abs() < 1e-12);
    }
    let forward_vol = table.column("forward_vol").unwrap().numbers().unwrap()[1];
    let known = ((0.55_f64.powi(2) * 168.0 - 0.25 * 24.0) / 144.0).sqrt();
    assert!((forward_vol - known).abs() < 1e-12);
}

#[test]
fn slices_observed_at_different_times_are_read_as_of_the_latest() {
    let mut slices = desk().slices().to_vec();
    slices[0].time = at(-12.0);
    let s = surface(slices.clone());
    assert_eq!(s.time(), at(0.0));
    let years = 36.0 * HOUR;
    let quoted = (slices[0].svi.total_variance(0.0) / years).sqrt();
    assert!((s.vol(100_000.0, at(24.0)).unwrap() - quoted).abs() < 1e-14);
}

/// `D·∫ payoff(F·exp(x − s²/2))·n(x/s)/s dx` by Simpson's rule on the side of
/// the strike that pays.
fn integral(
    forward: f64,
    strike: f64,
    vol: f64,
    years: f64,
    discount: f64,
    kind: OptionKind,
) -> f64 {
    let s = vol * years.sqrt();
    let edge = ((strike / forward).ln() + 0.5 * s * s) / s;
    let (lo, hi) = match kind {
        OptionKind::Call => (edge.max(-12.0), 12.0),
        OptionKind::Put => (-12.0, edge.min(12.0)),
    };
    let steps = 20_000;
    let h = (hi - lo) / f64::from(steps);
    let value = |z: f64| {
        let end = forward * (s * z - 0.5 * s * s).exp();
        let density = (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt();
        kind.sign() * (end - strike) * density
    };
    let sum: f64 = (0..=steps)
        .map(|i| {
            let weight = match i {
                _ if i == 0 || i == steps => 1.0,
                _ if i % 2 == 1 => 4.0,
                _ => 2.0,
            };
            weight * value(lo + h * f64::from(i))
        })
        .sum();
    discount * sum * h / 3.0
}

fn near(name: &str, found: f64, reference: f64, relative: f64, absolute: f64) {
    let error = (found - reference).abs();
    assert!(
        error <= relative * reference.abs() + absolute,
        "{name}: {found} against {reference}"
    );
}

#[test]
fn greeks_near_expiry_match_an_integral_of_the_payoff() {
    let s = desk();
    for left in [6.0, 1.0, 0.25, 1.0 / 60.0] {
        let now = at(24.0 - left);
        let years = left * HOUR;
        let deviation = 0.5 * years.sqrt();
        for (moneyness, kind) in [
            (-1.0, OptionKind::Put),
            (0.0, OptionKind::Call),
            (0.0, OptionKind::Put),
            (1.5, OptionKind::Call),
        ] {
            let strike = 100_000.0 * (moneyness * deviation).exp();
            let contract = option(strike, kind, 24.0);
            // The smile, restated from its definition.
            let shape = smile(0.50, 24.0);
            let vol_at = |forward: f64| {
                let x = (strike / forward).ln() - shape.m;
                let w = shape.a + shape.b * (shape.rho * x + x.hypot(shape.sigma));
                (w / (24.0 * HOUR)).sqrt()
            };
            let rate = -(0.9999_f64.ln()) / (24.0 * HOUR);
            let (f, v) = (100_000.0, vol_at(100_000.0));
            let value = |f, v, t: f64| integral(f, strike, v, t, (-rate * t).exp(), kind);
            let base = value(f, v, years);
            // Bumps scale with the standard deviation left.
            let (df, dv, dt) = (0.02 * f * deviation, 1e-3, 1e-3 * years);
            let vega = (value(f, v + dv, years) - value(f, v - dv, years)) / (2.0 * dv);
            let theta = -(value(f, v, years + dt) - value(f, v, years - dt)) / (2.0 * dt) / 365.0;
            for dynamics in [SmileDynamics::StickyStrike, SmileDynamics::StickyDelta] {
                let moved = |forward: f64| match dynamics {
                    SmileDynamics::StickyStrike => value(forward, v, years),
                    SmileDynamics::StickyDelta => value(forward, vol_at(forward), years),
                };
                let (up, down) = (moved(f + df), moved(f - df));
                let g = s.greeks(&contract, now, dynamics).unwrap();
                near("price", g.price, base, 1e-8, 1e-7);
                near("delta", g.delta, (up - down) / (2.0 * df), 3e-4, 1e-6);
                near(
                    "gamma",
                    g.gamma,
                    (up - 2.0 * base + down) / (df * df),
                    1e-3,
                    1e-9,
                );
                near("vega", g.vega, vega, 1e-4, 1e-4);
                near("theta", g.theta, theta, 1e-4, 1e-4);
                near("time left", g.market.vol, v, 1e-12, 0.0);
            }
        }
    }
}

#[test]
fn greeks_at_and_after_expiry() {
    let s = desk();
    let read = |strike, kind| {
        s.greeks(
            &option(strike, kind, 24.0),
            at(24.0),
            SmileDynamics::StickyDelta,
        )
        .unwrap()
    };
    let paid = read(99_000.0, OptionKind::Call);
    assert_eq!((paid.price, paid.delta), (1_000.0, 1.0));
    assert_eq!((paid.gamma, paid.vega, paid.theta), (0.0, 0.0, 0.0));
    assert_eq!(paid.market.discount, 1.0);
    let put = read(101_000.0, OptionKind::Put);
    assert_eq!((put.price, put.delta), (1_000.0, -1.0));
    assert_eq!(read(99_000.0, OptionKind::Put).delta, 0.0);

    let call = option(1e5, OptionKind::Call, 24.0);
    assert!(matches!(
        s.option_market(&call, at(25.0)),
        Err(ListedVolError::Expired { .. })
    ));
    assert!(matches!(
        s.option_market(&call, at(-1.0)),
        Err(ListedVolError::BeforeObservation { .. })
    ));
    let eth = ListedOption::new(ListedOptionTerms {
        underlying: "ETH".to_owned(),
        ..call.terms().clone()
    })
    .unwrap();
    assert!(matches!(
        s.option_market(&eth, at(0.0)),
        Err(ListedVolError::WrongContract { .. })
    ));
}

#[test]
fn sticky_strike_and_sticky_delta_part_on_the_same_move() {
    let s = desk();
    let move_by = 0.05;
    let strike_held = s
        .with_spot_shock(move_by, SmileDynamics::StickyStrike)
        .unwrap();
    let delta_held = s
        .with_spot_shock(move_by, SmileDynamics::StickyDelta)
        .unwrap();
    // Between listed expiries too.
    for hours in [24.0, 96.0, 168.0] {
        let expiry = at(hours);
        for shocked in [&strike_held, &delta_held] {
            let ratio = shocked.forward(expiry).unwrap() / s.forward(expiry).unwrap();
            assert!((ratio - 1.05).abs() < 1e-12);
        }
        for strike in [90_000.0, 100_000.0, 112_000.0] {
            let before = s.vol(strike, expiry).unwrap();
            assert!((strike_held.vol(strike, expiry).unwrap() - before).abs() < 1e-12);
            let moved = delta_held.vol(strike * 1.05, expiry).unwrap();
            assert!((moved - before).abs() < 1e-12);
        }
        for quote in [
            DeltaQuote::Put(0.25),
            DeltaQuote::Atm,
            DeltaQuote::Call(0.25),
        ] {
            let before = s.vol_at(quote, expiry).unwrap();
            assert!((delta_held.vol_at(quote, expiry).unwrap() - before).abs() < 1e-10);
            assert!((strike_held.vol_at(quote, expiry).unwrap() - before).abs() > 1e-3);
        }
    }
    // The skew is negative, so after a rise the 100,000 strike sits further
    // down the smile when the smile moves too: a higher volatility.
    let call = option(100_000.0, OptionKind::Call, 168.0);
    let vol = |s: &ListedVolSurface| s.option_market(&call, at(0.0)).unwrap().vol;
    assert!(vol(&delta_held) > vol(&strike_held) + 1e-3);

    // Each Greek predicts its own small shock, and not the other's.
    let price = |s: &ListedVolSurface| {
        let market = s.option_market(&call, at(0.0)).unwrap();
        call.model_price(&market, at(0.0)).unwrap()
    };
    let forward = s.forward(at(168.0)).unwrap();
    let slope = |dynamics| {
        let up = price(&s.with_spot_shock(1e-4, dynamics).unwrap());
        let down = price(&s.with_spot_shock(-1e-4, dynamics).unwrap());
        (up - down) / (2e-4 * forward)
    };
    let greeks = |dynamics| s.greeks(&call, at(0.0), dynamics).unwrap().delta;
    let (held, floating) = (SmileDynamics::StickyStrike, SmileDynamics::StickyDelta);
    assert!((slope(held) - greeks(held)).abs() < 1e-5);
    assert!((slope(floating) - greeks(floating)).abs() < 1e-5);
    assert!((greeks(held) - greeks(floating)).abs() > 1e-2);
    assert!(s.with_spot_shock(-1.0, held).is_err());
}

#[test]
fn chains_that_cannot_be_fitted_are_refused() {
    let spec = ListedVolSpec::default();
    let run = |chains: &[OptionChain], spec: &ListedVolSpec| {
        calibrate_listed_vols("BTC", "USDC", DeltaConvention::Fwd, chains, spec).unwrap_err()
    };
    let good = chain(&desk().slices()[0], OptionQuoteConvention::Vol);
    assert!(matches!(
        run(&[], &spec),
        ListedVolFitError::Surface(ListedVolError::Empty)
    ));
    assert!(matches!(
        run(&[good.clone(), good.clone()], &spec),
        ListedVolFitError::Surface(ListedVolError::DuplicateExpiry { .. })
    ));
    let mut late = good.clone();
    late.time = late.expiry;
    assert!(matches!(
        run(&[late], &spec),
        ListedVolFitError::Surface(ListedVolError::Expired { .. })
    ));
    let mut short = good.clone();
    short.quotes.truncate(5);
    short.quotes[4].value = 0.0;
    let refusal = run(&[short], &spec);
    assert!(matches!(
        refusal,
        ListedVolFitError::TooFewQuotes { usable: 4, .. }
    ));
    assert!(refusal.to_string().contains("value is not positive"));
    let never = ListedVolSpec {
        accept: 0.0,
        ..spec
    };
    assert!(matches!(
        run(&[good], &never),
        ListedVolFitError::InvalidAccept { .. }
    ));
    assert!(SviParameters::new(-1.0, 0.1, 0.0, 0.0, 0.1).is_err());
    assert!(SviParameters::new(0.1, 0.1, 1.0, 0.0, 0.1).is_err());
}
