//! Price distributions against prices differenced in strike and a lognormal
//! closed form, smiles held free of butterfly arbitrage, and chains built from
//! raw quotes. Every quote is synthetic.

use helixrs::{
    DeltaConvention, ListedOption, ListedOptionTerms, ListedVolFit, ListedVolSlice, ListedVolSpec,
    ListedVolSurface, MarketOptionQuote, OptionChain, OptionKind, OptionQuote,
    OptionQuoteConvention, OptionQuotesError, PriceDistribution, PriceDistributionError,
    PriceQuantilesError, QuoteRules, QuoteWeighting, RejectionReason, SmileDynamics, SviParameters,
    black76, calibrate_listed_vols, implied_forward, prepare_option_chain,
};
use jiff::{SignedDuration, Timestamp};

const YEAR_HOURS: f64 = 8760.0;
const FORWARD: f64 = 250.0;

fn at(hours: f64) -> Timestamp {
    let start: Timestamp = "2026-12-28T08:00:00Z".parse().unwrap();
    start + SignedDuration::from_secs_f64(hours * 3600.0)
}

fn svi(a: f64, b: f64, rho: f64, m: f64, sigma: f64) -> SviParameters {
    SviParameters::new(a, b, rho, m, sigma).unwrap()
}

fn surface(smiles: &[(f64, SviParameters)]) -> ListedVolSurface {
    let slice = |&(hours, svi)| ListedVolSlice {
        expiry: at(hours),
        time: at(0.0),
        forward: FORWARD,
        discount: 0.98,
        quote_convention: OptionQuoteConvention::Vol,
        svi,
    };
    let slices = smiles.iter().map(slice).collect();
    ListedVolSurface::new("SYN", "USD", DeltaConvention::Fwd, slices).unwrap()
}

/// A skewed quarter and a skewed year.
fn desk() -> ListedVolSurface {
    surface(&[
        (2190.0, svi(0.004, 0.04, -0.5, 0.01, 0.12)),
        (8760.0, svi(0.016, 0.09, -0.45, 0.02, 0.25)),
    ])
}

/// Undiscounted put premium off the surface, which the distribution never reads.
fn put(surface: &ListedVolSurface, hours: f64, strike: f64) -> f64 {
    let vol = surface.vol(strike, at(hours)).unwrap();
    black76(FORWARD, strike, vol, hours / YEAR_HOURS, OptionKind::Put).unwrap()
}

fn close(got: f64, want: f64, tolerance: f64) {
    assert!((got - want).abs() <= tolerance, "{got} against {want}");
}

#[test]
fn a_flat_smile_is_lognormal() {
    let w = 0.09_f64;
    let flat = surface(&[(8760.0, svi(w, 0.0, 0.0, 0.0, 1.0))]);
    let d = flat.distribution(at(8760.0)).unwrap();
    // The 90th percentile of a standard normal.
    let z = 1.281_551_565_544_600_4_f64;
    let price = FORWARD * (z * 0.3 - 0.045).exp();
    close(d.quantile(0.9).unwrap(), price, 1e-11 * FORWARD);
    close(d.probability_below(price), 0.9, 1e-15);
    close(d.probability_above(price), 0.1, 1e-15);
    let density = (-0.5 * z * z).exp() / (0.3 * price * std::f64::consts::TAU.sqrt());
    close(d.density(price), density, 1e-15);
    let (m, e) = (d.moments(), w.exp());
    close(m.mean, FORWARD, 0.0);
    close(m.variance, FORWARD * FORWARD * (e - 1.0), 1e-7);
    close(m.skewness, (e + 2.0) * (e - 1.0).sqrt(), 1e-10);
    let kurtosis = e.powi(4) + 2.0 * e.powi(3) + 3.0 * e.powi(2) - 6.0;
    close(m.excess_kurtosis, kurtosis, 1e-9);
    assert_eq!(d.negative_probability(), 0.0);
}

#[test]
fn probabilities_and_densities_match_differenced_prices() {
    let s = desk();
    // Listed, between the two, before the first and after the last.
    for hours in [2190.0, 5000.0, 8760.0, 700.0, 12_000.0] {
        let d = s.distribution(at(hours)).unwrap();
        for strike in [150.0, 200.0, 240.0, 250.0, 262.0, 300.0, 400.0] {
            let h = 3e-4 * strike;
            let p = |i: f64| put(&s, hours, strike + i * h);
            let slope = (p(-2.0) - 8.0 * p(-1.0) + 8.0 * p(1.0) - p(2.0)) / (12.0 * h);
            let bend = (-p(-2.0) + 16.0 * p(-1.0) - 30.0 * p(0.0) + 16.0 * p(1.0) - p(2.0))
                / (12.0 * h * h);
            close(d.probability_below(strike), slope, 1e-10);
            close(d.density(strike), bend, 1e-9);
            close(
                d.probability_below(strike) + d.probability_above(strike),
                1.0,
                1e-15,
            );
        }
        for q in [1e-9, 1e-4, 0.01, 0.3, 0.5, 0.77, 0.99, 1.0 - 1e-6] {
            let back = d.probability_below(d.quantile(q).unwrap());
            close(back, q, 1e-13_f64.max(1e-12 * q));
        }
        let (low, high) = (d.quantile(0.2).unwrap(), d.quantile(0.9).unwrap());
        close(d.probability_between(low, high), 0.7, 1e-12);
    }
}

/// `E[f(price)]` by Simpson's rule in log price.
fn expect(d: &PriceDistribution, f: impl Fn(f64) -> f64) -> f64 {
    let (n, reach) = (40_000, 12.0);
    let h = 2.0 * reach / f64::from(n);
    (0..=n)
        .map(|i| {
            let price = FORWARD * (-reach + h * f64::from(i)).exp();
            let weight = match i {
                0 => 1.0,
                _ if i == n => 1.0,
                _ if i % 2 == 1 => 4.0,
                _ => 2.0,
            };
            weight * h / 3.0 * d.density(price) * price * f(price)
        })
        .sum()
}

#[test]
fn moments_cover_the_whole_distribution() {
    let d = desk().distribution(at(8760.0)).unwrap();
    let m = d.moments();
    close(expect(&d, |_| 1.0), 1.0, 1e-10);
    close(expect(&d, |x| x), FORWARD, 1e-8);
    let central = |n: i32| expect(&d, |x| (x - FORWARD).powi(n));
    let deviation = m.variance.sqrt();
    close(m.variance / central(2), 1.0, 1e-9);
    close(m.skewness, central(3) / deviation.powi(3), 1e-6);
    close(
        m.excess_kurtosis,
        central(4) / deviation.powi(4) - 3.0,
        1e-4,
    );
}

#[test]
fn vol_records_read_the_surface() {
    let s = desk();
    let days = [at(2190.0), at(5000.0)];
    let given = s.vol_records(Some(&[200.0, 260.0]), &days).unwrap();
    let own = s.vol_records(None, &days).unwrap();
    assert_eq!((given.len(), own.len()), (4, 202));
    for table in [&given, &own] {
        let read = |name: &str| table.column(name).unwrap().numbers().unwrap();
        for i in 0..table.len() {
            let expiry = days[i * 2 / table.len()];
            let (strike, forward) = (read("strike")[i], read("forward")[i]);
            close(read("vol")[i], s.vol(strike, expiry).unwrap(), 1e-14);
            close(forward, s.forward(expiry).unwrap(), 0.0);
            close(read("log_moneyness")[i], (strike / forward).ln(), 1e-14);
        }
    }
    assert!(s.vol_records(Some(&[0.0]), &days).is_err());
    assert!(s.vol_records(None, &[at(-1.0)]).is_err());
}

#[test]
fn moments_between_two_prices_are_conditional() {
    let d = desk().distribution(at(8760.0)).unwrap();
    let (low, high) = (180.0, 330.0);
    let m = d.moments_between(low, high);
    // Midpoint sums over the range, which share nothing with the method.
    let n = 200_000;
    let step = (high - low) / f64::from(n);
    let prices = (0..n).map(|i| low + step * (f64::from(i) + 0.5));
    let over = |f: &dyn Fn(f64) -> f64| -> f64 {
        prices.clone().map(|x| step * d.density(x) * f(x)).sum()
    };
    let mass = over(&|_| 1.0);
    close(mass, d.probability_between(low, high), 1e-9);
    let mean = over(&|x| x) / mass;
    let central = |n: i32| over(&|x| (x - mean).powi(n)) / mass;
    close(m.mean, mean, 1e-7);
    close(m.variance, central(2), 1e-4);
    close(m.skewness, central(3) / central(2).powf(1.5), 1e-7);
    close(
        m.excess_kurtosis,
        central(4) / central(2).powi(2) - 3.0,
        1e-7,
    );

    let (wide, whole) = (d.moments_between(0.0, f64::INFINITY), d.moments());
    close(wide.mean, whole.mean, 1e-7);
    close(wide.variance / whole.variance, 1.0, 1e-7);
    let steep = surface(&[(8760.0, svi(0.04, 0.5, 0.0, 0.0, 0.3))]);
    let steep = steep.distribution(at(8760.0)).unwrap();
    assert!(steep.moments_between(100.0, 600.0).variance.is_finite());
    assert!(steep.moments_between(100.0, 100.0).mean.is_nan());
}

#[test]
fn a_steep_call_wing_has_infinite_moments() {
    // Slopes of 0.16, 0.25 and 0.5 keep moments below 3.6, 2.5 and 1.6.
    let moments = |b: f64| {
        let s = surface(&[(8760.0, svi(0.04, b, 0.0, 0.0, 0.3))]);
        s.distribution(at(8760.0)).unwrap().moments()
    };
    let (third, second, none) = (moments(0.16), moments(0.25), moments(0.5));
    assert!(third.skewness.is_finite() && third.excess_kurtosis == f64::INFINITY);
    assert!(second.variance.is_finite() && second.skewness == f64::INFINITY);
    assert!(none.mean == FORWARD && none.variance == f64::INFINITY && none.skewness.is_nan());
}

#[test]
fn prices_and_probabilities_out_of_range() {
    let s = desk();
    let d = s.distribution(at(2190.0)).unwrap();
    for price in [0.0, -5.0] {
        assert!(d.density(price) == 0.0 && d.probability_below(price) == 0.0);
        assert_eq!(d.probability_above(price), 1.0);
    }
    assert!(d.probability_below(f64::INFINITY) == 1.0 && d.density(f64::INFINITY) == 0.0);
    assert!(d.density(f64::NAN).is_nan() && d.probability_below(f64::NAN).is_nan());
    for value in [0.0, 1.0, -0.1, f64::NAN] {
        assert!(matches!(
            d.quantile(value),
            Err(PriceDistributionError::InvalidProbability { .. })
        ));
    }
    assert_eq!(
        d.prices(1, 0.01),
        Err(PriceDistributionError::TooFewPoints { points: 1 })
    );
    let grid = d.prices(5, 0.01).unwrap();
    close(grid[0], d.quantile(0.01).unwrap(), 1e-12);
    close(grid[4], d.quantile(0.99).unwrap(), 1e-9);
    assert_eq!(d.records(&grid).len(), 5);
    assert!(s.distribution(at(-1.0)).is_err());
    let fan = s.quantile_records(&[0.1, 0.5, 0.9], &[at(2190.0), at(5000.0)]);
    let fan = fan.unwrap();
    let prices = fan.column("price").unwrap().numbers().unwrap();
    close(prices[0], d.quantile(0.1).unwrap(), 0.0);
    assert!(prices[5] > prices[2] && prices[3] < prices[0]);
    assert!(matches!(
        s.quantile_records(&[2.0], &[at(2190.0)]),
        Err(PriceQuantilesError::Distribution(_))
    ));
    assert!(matches!(
        s.quantile_records(&[0.5], &[at(-1.0)]),
        Err(PriceQuantilesError::Surface(_))
    ));
}

/// Volatility quotes read off `smile`, `width` wide on each side.
fn vol_chain(hours: f64, smile: &SviParameters, width: f64) -> OptionChain {
    let quotes = (-15..=15)
        .map(|i| {
            let k = width * f64::from(i) / 15.0;
            OptionQuote {
                strike: FORWARD * k.exp(),
                kind: if i < 0 {
                    OptionKind::Put
                } else {
                    OptionKind::Call
                },
                value: (smile.total_variance(k) / (hours / YEAR_HOURS)).sqrt(),
                weight: 1.0,
            }
        })
        .collect();
    OptionChain {
        expiry: at(hours),
        time: at(0.0),
        forward: FORWARD,
        discount: 0.98,
        quote_convention: OptionQuoteConvention::Vol,
        quotes,
    }
}

fn fit(chains: &[OptionChain], butterfly_free: bool) -> ListedVolFit {
    let spec = ListedVolSpec {
        butterfly_free,
        ..ListedVolSpec::default()
    };
    calibrate_listed_vols("SYN", "USD", DeltaConvention::Fwd, chains, &spec).unwrap()
}

#[test]
fn a_butterfly_free_fit_has_no_negative_density() {
    // A published smile whose density is negative near k = 0.8.
    let bad = svi(-0.0410, 0.1331, 0.3060, 0.3586, 0.4153);
    let good = desk().slices()[1].svi;
    let chains = [vol_chain(4380.0, &good, 0.8), vol_chain(8760.0, &bad, 1.2)];
    let (raw, free) = (fit(&chains, false), fit(&chains, true));
    let negative = |fit: &ListedVolFit, hours| {
        let d = fit.svi.distribution(at(hours)).unwrap();
        d.negative_probability()
    };
    assert!(negative(&raw, 8760.0) > 4e-5);
    assert_eq!(negative(&free, 8760.0), 0.0);
    let butterflies = |fit: &ListedVolFit| {
        let found = fit.svi.arbitrage();
        found
            .iter()
            .filter(|a| a.kind == helixrs::ArbitrageKind::Butterfly)
            .count()
    };
    assert_eq!((butterflies(&raw), butterflies(&free)), (1, 0));
    // A sound smile is left alone, and the other stays close to its quotes.
    assert_eq!(free.svi.slices()[0], raw.svi.slices()[0]);
    // A constrained optimiser over the same errors reaches 0.00642.
    close(free.svi_fits[1].rms_error, 0.006_42, 1e-4);
    assert!(free.svi_fits[1].rms_error < 0.2 * free.ssvi_fits[1].rms_error);
}

#[test]
fn a_butterfly_free_fit_is_free_wherever_it_is_read() {
    // Scattered quotes, steep wings and a short expiry, all from fixed numbers.
    for (i, (hours, skew)) in [(240.0, 2.5), (720.0, 1.4), (4380.0, 0.7), (17_520.0, 0.35)]
        .into_iter()
        .enumerate()
    {
        let mut quotes = vol_chain(hours, &svi(0.01, 0.01, 0.0, 0.0, 0.1), 0.6);
        for (j, quote) in quotes.quotes.iter_mut().enumerate() {
            let k = (quote.strike / FORWARD).ln();
            let noise = 0.01 * (7.0 * count(j) + count(i)).sin();
            quote.value = 0.25 + skew * (k * k + 2e-4).sqrt() - 0.3 * skew * k + noise;
        }
        let fitted = fit(&[quotes], true);
        let smile = fitted.svi.slices()[0].svi;
        for step in -60_000..=60_000 {
            let k = 1e-4 * f64::from(step);
            assert!(smile.butterfly(k) >= -1e-12, "{hours}h at {k}");
        }
        assert!(fitted.svi_fits[0].rms_error <= fitted.ssvi_fits[0].rms_error + 1e-9);
    }
}

fn count(i: usize) -> f64 {
    f64::from(u32::try_from(i).unwrap())
}

#[test]
fn rho_holds_the_forward() {
    let s = desk();
    let call = ListedOption::new(ListedOptionTerms {
        underlying: "SYN".to_owned(),
        quote: "USD".to_owned(),
        strike: 255.0,
        expiry: at(2190.0),
        kind: OptionKind::Call,
        multiplier: 1.0,
    })
    .unwrap();
    let when = at(1000.0);
    let g = s.greeks(&call, when, SmileDynamics::StickyStrike).unwrap();
    let years = 1190.0 / YEAR_HOURS;
    let price = |bump: f64| {
        let mut market = g.market;
        market.discount *= (-bump * years).exp();
        call.model_price(&market, when).unwrap()
    };
    close(g.rho, (price(1e-4) - price(-1e-4)) / 2e-4, 1e-7);
    assert!(g.rho < 0.0);
}

/// Bids and asks around prices at a flat 30% volatility, 1% apart.
fn market_quotes(hours: f64, discount: f64) -> Vec<MarketOptionQuote> {
    let years = hours / YEAR_HOURS;
    (0..15)
        .flat_map(|i| {
            let strike = 180.0 + 10.0 * f64::from(i);
            [OptionKind::Call, OptionKind::Put].map(|kind| {
                let mid = discount * black76(FORWARD, strike, 0.3, years, kind).unwrap();
                MarketOptionQuote {
                    strike,
                    kind,
                    bid: Some(0.995 * mid),
                    ask: Some(1.005 * mid),
                    last: Some(0.9 * mid),
                    volume: Some(100.0),
                    time: Some(at(-1.0)),
                }
            })
        })
        .collect()
}

#[test]
fn raw_quotes_give_back_the_forward_and_the_volatility() {
    let quotes = market_quotes(2190.0, 0.98);
    let rules = QuoteRules::default();
    let prepare = |quotes: &[MarketOptionQuote], rules: &QuoteRules| {
        prepare_option_chain(at(2190.0), at(0.0), None, 0.98, quotes, rules)
    };
    let ready = prepare(&quotes, &rules).unwrap();
    let found = ready.implied_forward.unwrap();
    close(ready.chain.forward, FORWARD, 1e-11);
    assert_eq!(found.strikes, 7);
    // Each strike keeps the side that is out of the money.
    let in_the_money = |r: &helixrs::RejectedQuote| r.reason == RejectionReason::InTheMoney;
    assert!(ready.rejected.iter().all(in_the_money));
    let sides = ready.chain.quotes.iter();
    assert!(sides.clone().count() >= 15);
    assert!(
        sides
            .clone()
            .all(|q| q.kind.sign() * (q.strike - FORWARD) >= 0.0)
    );
    assert!(found.low <= found.forward && found.forward <= found.high);
    let vol = fit(&[ready.chain], false).svi.vol(230.0, at(2190.0));
    close(vol.unwrap(), 0.3, 1e-6);

    // One bad quote at the money moves the median by nothing.
    let mut spoiled = quotes.clone();
    let call = spoiled.iter_mut().find(|q| q.strike == 250.0).unwrap();
    (call.bid, call.ask) = (Some(20.0), Some(20.2));
    let found = prepare(&spoiled, &rules).unwrap().implied_forward.unwrap();
    close(found.forward, FORWARD, 1e-11);
    assert!(found.high > FORWARD + 1.0);

    let calls: Vec<_> = quotes
        .iter()
        .copied()
        .filter(|q| q.kind == OptionKind::Call)
        .collect();
    let refused = prepare(&calls, &rules).unwrap_err();
    assert!(matches!(
        refused,
        OptionQuotesError::NoPair { expiry: Some(_) }
    ));
    let given = prepare_option_chain(at(2190.0), at(0.0), Some(249.0), 0.98, &calls, &rules);
    let given = given.unwrap();
    assert!(given.implied_forward.is_none() && given.chain.forward == 249.0);
    // With no puts to read instead, calls in the money stay.
    assert_eq!(given.chain.quotes.len(), 15);

    let pairs = [
        (240.0, 19.8, 10.0),
        (260.0, 10.0, 19.8),
        (250.0, f64::NAN, 1.0),
    ];
    close(
        implied_forward(&pairs, 0.98, 7).unwrap().forward,
        250.0,
        1e-12,
    );
    assert!(implied_forward(&pairs, 0.0, 7).is_err());
}

#[test]
fn each_rule_sets_aside_its_quotes() {
    let quote = market_quotes(2190.0, 1.0)[0];
    let strict = QuoteRules {
        max_age: Some(SignedDuration::from_hours(24)),
        max_relative_spread: Some(0.5),
        min_volume: Some(5.0),
        ..QuoteRules::default()
    };
    let read = |quote: MarketOptionQuote, rules: &QuoteRules| {
        prepare_option_chain(at(2190.0), at(0.0), Some(250.0), 1.0, &[quote], rules).unwrap()
    };
    let none = None;
    for (quote, reason) in [
        (
            MarketOptionQuote {
                strike: 0.0,
                ..quote
            },
            RejectionReason::InvalidStrike,
        ),
        (
            MarketOptionQuote {
                bid: Some(0.0),
                ..quote
            },
            RejectionReason::NoBid,
        ),
        (
            MarketOptionQuote { bid: none, ..quote },
            RejectionReason::NoBid,
        ),
        (
            MarketOptionQuote { ask: none, ..quote },
            RejectionReason::NoPrice,
        ),
        (
            MarketOptionQuote {
                bid: none,
                ask: Some(f64::NAN),
                last: none,
                ..quote
            },
            RejectionReason::NoPrice,
        ),
        (
            MarketOptionQuote {
                bid: Some(9.0),
                ask: Some(8.0),
                ..quote
            },
            RejectionReason::Crossed,
        ),
        (
            MarketOptionQuote {
                bid: Some(5.0),
                ask: Some(15.0),
                ..quote
            },
            RejectionReason::WideSpread,
        ),
        (
            MarketOptionQuote {
                time: Some(at(-25.0)),
                ..quote
            },
            RejectionReason::Stale,
        ),
        (
            MarketOptionQuote {
                volume: Some(4.0),
                ..quote
            },
            RejectionReason::LowVolume,
        ),
        (
            MarketOptionQuote {
                volume: none,
                ..quote
            },
            RejectionReason::LowVolume,
        ),
    ] {
        let rejected = read(quote, &strict).rejected;
        assert_eq!(rejected.len(), 1, "{reason}");
        assert_eq!(rejected[0].reason, reason);
    }
}

#[test]
fn the_last_price_stands_in_for_a_missing_bid_and_ask() {
    let quote = market_quotes(2190.0, 1.0)[0];
    let value = |quote: MarketOptionQuote, prefer_last| {
        let rules = QuoteRules {
            prefer_last,
            ..QuoteRules::default()
        };
        let ready = prepare_option_chain(at(2190.0), at(0.0), Some(250.0), 1.0, &[quote], &rules);
        ready.unwrap().chain.quotes[0].value
    };
    let last = quote.last.unwrap();
    let mid = f64::midpoint(quote.bid.unwrap(), quote.ask.unwrap());
    let traded = MarketOptionQuote {
        bid: None,
        ask: None,
        time: None,
        ..quote
    };
    close(value(quote, false), mid, 0.0);
    close(value(traded, false), last, 0.0);
    close(value(quote, true), last, 0.0);
}

#[test]
fn weights_follow_the_spread_or_the_volume() {
    let base = market_quotes(2190.0, 1.0)[0];
    let with = |spread: f64, volume| MarketOptionQuote {
        bid: Some(50.0 - 0.5 * spread),
        ask: Some(50.0 + 0.5 * spread),
        volume: Some(volume),
        ..base
    };
    let quotes = [with(1.0, 0.0), with(2.0, 9.0), with(4.0, 99.0)];
    let weigh = |weighting| {
        let rules = QuoteRules {
            weighting,
            ..QuoteRules::default()
        };
        let ready = prepare_option_chain(at(2190.0), at(0.0), Some(250.0), 1.0, &quotes, &rules);
        let quotes = ready.unwrap().chain.quotes;
        [quotes[0].weight, quotes[1].weight, quotes[2].weight]
    };
    let near = |got: [f64; 3], want: [f64; 3]| {
        for (g, w) in got.iter().zip(want) {
            close(*g, w, 1e-14);
        }
    };
    near(weigh(QuoteWeighting::Equal), [1.0, 1.0, 1.0]);
    near(weigh(QuoteWeighting::Spread), [1.0, 0.5, 0.25]);
    near(weigh(QuoteWeighting::Volume), [0.01, 0.5, 1.0]);
}
