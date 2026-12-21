//! The EUR/USD vol surface at the 2 November 2026 close: smiles, deltas,
//! strikes — the Rust twin of `examples/python/fx/fx_vol_surface.py`, step for
//! step on the same verbs.
//!
//! What it is: one smile per expiry for a currency pair, marked from the three
//! quotes the interbank market makes per expiry; every FX option on the pair
//! reads its vol from it at its expiry and strike.
//!
//! Convention: smiles are quoted in delta: ATM (the delta-neutral straddle),
//! the 25-delta risk reversal RR (25C less 25P) and butterfly BF (the wings'
//! average over ATM), so 25P = ATM + BF - RR/2 and 25C = ATM + BF + RR/2.
//! EUR/USD is spot delta, premium unadjusted; time is ACT/365 fixed. Between
//! expiries a quote's vol is linear in total variance; within an expiry the
//! vol is linear in log-moneyness between node strikes and flat beyond.
//!
//! What it shows: 1. a surface pinned on a market; 2. the smiles as node vols;
//! 3. the nodes on the strike axis from the market's forward; 4. between the
//! nodes and beyond the wings; 5. between expiries; 6. forward against spot
//! delta; 7. scenarios move RR and BF, not ATM.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS`
//! (made-up spots) from the shared market in `src/lib.rs`. The vol quotes are
//! made-up data for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example fx-fx_vol_surface

use helixio_examples::{EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, fx_rates, quote_sheet};
use helixrs::Result;
use jiff::civil::{Date, date};
// `fx_delta` is the spelling the Python package gives the same function.
use helixrs::delta as fx_delta;
use helixrs::{
    Currency, CurrencyPair, DayCountFraction, DeltaConvention, DeltaQuote, FxVolSmile,
    FxVolSurface, MarketContext, OptionKind, Scenario, atm_delta_neutral_strike, strike_from_delta,
};

/// One expiry's smile quotes: (expiry, ATM vol, 25-delta RR, 25-delta BF).
type SmileRow = (Date, f64, f64, f64);

// Made-up data for illustration, not a market record: (expiry, ATM vol,
// 25-delta risk reversal, 25-delta butterfly) at one, three, six and twelve
// months. Euro puts over calls (RR < 0), wings over ATM (BF > 0).
const QUOTES: [SmileRow; 4] = [
    (date(2026, 12, 2), 0.0690, -0.0040, 0.0015),
    (date(2027, 2, 2), 0.0715, -0.0050, 0.0018),
    (date(2027, 5, 3), 0.0740, -0.0062, 0.0021),
    (date(2027, 11, 2), 0.0765, -0.0072, 0.0025),
];
const DELIVERY: Date = date(2027, 2, 4);

fn three_month() -> Date {
    QUOTES[1].0
}

fn quote(spelling: &str) -> DeltaQuote {
    spelling.parse().expect("a delta quote")
}

fn years(to: Date) -> f64 {
    f64::from((to - MARKET_DATE).get_days()) / 365.0
}

/// Where step 3 placed the three-month nodes, for the steps after it.
struct Nodes {
    forward: f64,
    p_eur: f64,
    tau: f64,
    vols: [f64; 3],
    strikes: [f64; 3],
}

// --- 1. Build the surface and pin it -------------------------------------------
// The surface takes the quotes as the market makes them, with the delta
// convention they were made in and the day count options count their life on.
// A market holds one surface per pair; an option on the pair reads it there.
fn build_and_pin(pair: CurrencyPair) -> Result<(FxVolSurface, MarketContext)> {
    let smiles = QUOTES
        .iter()
        .map(|&(expiry, atm, rr, bf)| Ok((expiry, FxVolSmile::from_quotes(atm, rr, bf)?)))
        .collect::<Result<Vec<_>>>()?;
    let surface = FxVolSurface::new(pair, DeltaConvention::Spot, MARKET_DATE, smiles)?
        .with_day_count(DayCountFraction::Act365Fixed);
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(pair.quote, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(pair.base, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?)
        .with_fx_vols(surface.clone());
    let pinned = market.fx_vols(pair)?;
    println!(
        "{} expiries on {}",
        pinned.expiries().len(),
        pinned.day_count().code()
    );
    let expected: Vec<Date> = QUOTES.iter().map(|q| q.0).collect();
    assert_eq!(pinned.expiries(), expected);
    Ok((surface, market))
}

// --- 2. Each smile as three node vols ------------------------------------------
// The risk reversal is the call wing less the put wing; the butterfly lifts
// both wings above ATM. Here the put wing is the highest vol: the market pays
// more for protection against a falling euro.
fn node_vols(surface: &FxVolSurface) {
    for &(expiry, atm, rr, bf) in &QUOTES {
        let smile = surface.smile(expiry).expect("a stored smile");
        let (put, at_the_money, call) = (smile.vols()[0], smile.vols()[1], smile.vols()[2]);
        let row: Vec<String> = smile
            .quotes()
            .iter()
            .zip(smile.vols())
            .map(|(q, v)| format!("{q} {:.4}%", v * 100.0))
            .collect();
        println!("{}  {}", expiry, row.join("  "));
        assert_eq!(smile.quotes(), &[quote("25P"), quote("ATM"), quote("25C")]);
        assert!(
            (put - (atm + bf - rr / 2.0)).abs() < 1e-15
                && (at_the_money - atm).abs() < f64::EPSILON
        );
        assert!(((call - put) - rr).abs() < 1e-15);
    }
}

// --- 3. The nodes on the strike axis -------------------------------------------
// A quote names an option, not a strike. To place it, a desk needs the
// forward to delivery and the euro discount factor (what turns forward delta
// into spot delta), both off the market. The ATM node sits at the
// delta-neutral strike F x exp(vol^2 t / 2); each wing where an option of its
// kind has spot delta 0.25 at the wing's own vol. Read at those strikes the
// surface gives back the node vols, and a trade labelled 25-delta resolves on
// the smile to the same strike.
fn nodes_on_strikes(
    surface: &FxVolSurface,
    market: &MarketContext,
    pair: CurrencyPair,
) -> Result<Nodes> {
    let (eur, usd) = (pair.base, pair.quote);
    let p_eur = market.discount_factor(eur, eur, DELIVERY)?;
    let forward = market.fx_rate_today(pair, eur, usd)? * p_eur
        / market.discount_factor(usd, usd, DELIVERY)?;
    let tau = years(three_month());
    let smile = surface.smile(three_month()).expect("a stored smile");
    let vols = [smile.vols()[0], smile.vols()[1], smile.vols()[2]];
    let spot = DeltaConvention::Spot;
    let strikes = [
        strike_from_delta(-0.25, forward, vols[0], tau, p_eur, spot)?,
        atm_delta_neutral_strike(forward, vols[1], tau, spot),
        strike_from_delta(0.25, forward, vols[2], tau, p_eur, spot)?,
    ];
    let view = surface.view::<f64>();
    for ((name, strike), vol) in ["25P", "ATM", "25C"].iter().zip(strikes).zip(vols) {
        let read = view.vol_at_strike(three_month(), strike, forward, p_eur)?;
        println!("3M {name}: strike {strike:.6}  vol {:.4}%", read * 100.0);
        assert!((read - vol).abs() < 1e-14);
    }
    assert!(strikes[0] < forward && forward < strikes[1] && strikes[1] < strikes[2]);
    assert!((strikes[1] - forward * (0.5 * vols[1].powi(2) * tau).exp()).abs() < 1e-12);
    assert!((view.strike_at_delta(three_month(), 0.25, forward, p_eur)? - strikes[2]).abs() < 1e-9);
    Ok(Nodes {
        forward,
        p_eur,
        tau,
        vols,
        strikes,
    })
}

// --- 4. Between the nodes and beyond the wings ---------------------------------
// Between two node strikes the vol is linear in log(K / F); past the outer
// nodes it is held at the wing's vol, so a deep out-of-the-money option is
// not priced off an extrapolated smile.
fn between_and_beyond(surface: &FxVolSurface, n: &Nodes) -> Result<()> {
    let view = surface.view::<f64>();
    let read = |strike: f64| view.vol_at_strike(three_month(), strike, n.forward, n.p_eur);
    let mid = (n.strikes[0] * n.strikes[1]).sqrt(); // halfway in log-moneyness
    let (between, far_put, far_call) = (
        read(mid)?,
        read(0.95 * n.strikes[0])?,
        read(1.05 * n.strikes[2])?,
    );
    println!(
        "halfway 25P-ATM {:.4}%; beyond the wings {:.4}% / {:.4}%",
        between * 100.0,
        far_put * 100.0,
        far_call * 100.0
    );
    let weight = (mid / n.strikes[0]).ln() / (n.strikes[1] / n.strikes[0]).ln();
    assert!((between - (n.vols[0] + (n.vols[1] - n.vols[0]) * weight)).abs() < 1e-14);
    assert!(far_put.to_bits() == n.vols[0].to_bits() && far_call.to_bits() == n.vols[2].to_bits());
    Ok(())
}

// --- 5. Between expiries -------------------------------------------------------
// An option expiring between two quoted expiries reads each quote's vol
// linear in total variance sigma^2 t, the quantity that adds up over time;
// interpolating the vol itself would give another number.
fn between_expiries(surface: &FxVolSurface) -> Result<()> {
    let view = surface.view::<f64>();
    let (on, six_month) = (date(2027, 4, 1), QUOTES[2].0);
    let (t0, t1, t) = (years(three_month()), years(six_month), years(on));
    let w = (t - t0) / (t1 - t0);
    for &node in surface.quotes() {
        let (v0, v1) = (
            view.vol_at_quote(three_month(), node)?,
            view.vol_at_quote(six_month, node)?,
        );
        let vol = view.vol_at_quote(on, node)?;
        println!(
            "{on} {node}: {:.4}% in total variance, {:.4}% linear in vol",
            vol * 100.0,
            (v0 + (v1 - v0) * w) * 100.0
        );
        assert!((vol - ((v0 * v0 * t0 * (1.0 - w) + v1 * v1 * t1 * w) / t).sqrt()).abs() < 1e-14);
    }
    Ok(())
}

// --- 6. Forward delta against spot delta ---------------------------------------
// Forward delta is N(d1): the forward hedge. Spot delta discounts it by the
// euro discount factor to delivery: the spot hedge, which is what EUR/USD
// quotes in. At the delta-neutral strike the call's forward delta is one half
// and its spot delta half the discount factor; at the 25C strike the spot
// delta is 0.25, as the quote said.
fn forward_against_spot(n: &Nodes) {
    let call = OptionKind::Call;
    let forward_delta = fx_delta(
        n.forward,
        n.strikes[1],
        n.vols[1],
        n.tau,
        n.p_eur,
        DeltaConvention::Fwd,
        call,
    );
    let spot_delta = fx_delta(
        n.forward,
        n.strikes[1],
        n.vols[1],
        n.tau,
        n.p_eur,
        DeltaConvention::Spot,
        call,
    );
    let wing_delta = fx_delta(
        n.forward,
        n.strikes[2],
        n.vols[2],
        n.tau,
        n.p_eur,
        DeltaConvention::Spot,
        call,
    );
    println!(
        "ATM call: forward delta {forward_delta:.6}, spot delta {spot_delta:.6}; 25C spot delta {wing_delta:.6}"
    );
    assert!((forward_delta - 0.5).abs() < 1e-12);
    assert!((spot_delta - n.p_eur * forward_delta).abs() < 1e-15);
    assert!((wing_delta - 0.25).abs() < 1e-10);
}

// --- 7. Scenarios move the smile as it is quoted -------------------------------
// A trader's skew view is a risk reversal move, a tails view a butterfly
// move, both in vol points. A risk reversal move adds half to the call wing
// and takes half off the put wing; a butterfly move lifts both. ATM stays put.
fn scenarios(market: &MarketContext, pair: CurrencyPair, n: &Nodes) -> Result<()> {
    let moved = |label: &str, selector: &str, amount: f64| -> Result<Vec<f64>> {
        let shocked = market
            .under(&Scenario::new(label).shift(selector.parse::<helixrs::Selector>()?, amount))?;
        Ok(shocked
            .fx_vols(pair)?
            .smile(three_month())
            .expect("a stored smile")
            .vols()
            .to_vec())
    };
    let moved_rr = moved("skew", "fx_rr(EUR/USD)", 0.0020)?;
    let moved_bf = moved("tails", "fx_bf(EUR/USD)", 0.0010)?;
    let show = |vols: &[f64]| {
        vols.iter()
            .map(|v| format!("{:.4}%", v * 100.0))
            .collect::<Vec<_>>()
    };
    println!(
        "RR +0.20: {:?}; BF +0.10: {:?}",
        show(&moved_rr),
        show(&moved_bf)
    );
    assert!(((moved_rr[2] - moved_rr[0]) - (n.vols[2] - n.vols[0] + 0.0020)).abs() < 1e-15);
    assert!(
        (moved_bf[0] - n.vols[0] - 0.0010).abs() < 1e-15
            && (moved_bf[2] - n.vols[2] - 0.0010).abs() < 1e-15
    );
    assert!(
        moved_rr[1].to_bits() == n.vols[1].to_bits()
            && moved_bf[1].to_bits() == n.vols[1].to_bits()
    );
    Ok(())
}

fn main() -> Result<()> {
    let (eur, usd): (Currency, Currency) = (Currency::EUR, Currency::USD);
    let pair = CurrencyPair::new(eur, usd);
    let (surface, market) = build_and_pin(pair)?;
    node_vols(&surface);
    let nodes = nodes_on_strikes(&surface, &market, pair)?;
    between_and_beyond(&surface, &nodes)?;
    between_expiries(&surface)?;
    forward_against_spot(&nodes);
    scenarios(&market, pair, &nodes)
}
