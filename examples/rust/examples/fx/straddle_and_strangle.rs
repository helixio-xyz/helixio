//! An ATM straddle and a 25-delta strangle on EUR/USD, at the 2 November 2026
//! close — the Rust twin of `examples/python/fx/straddle_and_strangle.py`, step
//! for step on the same verbs.
//!
//! What it is: a straddle is a call and a put at one strike, a strangle a put
//! below and a call above; both are long volatility. They are also how the FX
//! options market quotes its smile: ATM is the delta-neutral straddle, the
//! butterfly is read off the 25-delta strangle.
//!
//! Convention: the ATM straddle is struck at the delta-neutral strike (DNS),
//! where the legs' deltas cancel: F x exp(vol^2 t / 2) for spot delta, premium
//! unadjusted. A strategy trades as one ticket, quoted on one flat vol that
//! reprices both legs together.
//!
//! What it shows: 1. a market with a three-month smile; 2. the DNS straddle,
//! worth its legs, deltas cancelling; 3. its one-vol quote is ATM; 4. the
//! 25-delta strangle, cheaper, quoted above ATM by about the butterfly, and
//! repriced on a flat smile; 5. legs on two pairs are refused.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE`, `GBP_CLOSE` (made-up par closes) and
//! `FX_SPOTS` (made-up spots) from the shared market in `src/lib.rs`. The
//! smile is made-up data for illustration, not a market record; so are the
//! trade terms. Gap: a straddle of two European swaptions is not shown here.
//!
//! Run:  cargo run -p helixio-examples --example fx-straddle_and_strangle

use helixio_examples::{
    EUR_CLOSE, FX_SPOTS, GBP_CLOSE, MARKET_DATE, USD_SOFR_CLOSE, fx_rates, quote_sheet,
};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Currency, CurrencyPair, DeltaConvention, FxOption, FxOptionDiagnostics,
    FxVolSmile, FxVolSurface, MarketContext, OptionKind, PricingRiskFactors, Straddle, Strike,
    atm_delta_neutral_strike,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: the three-month EUR/USD
// smile, ATM vol 7.20%, 25-delta risk reversal -0.55%, butterfly 0.19%.
const EXPIRY: Date = date(2027, 2, 2);
const DELIVERY: Date = date(2027, 2, 4);
const ATM: f64 = 0.0720;
const RR: f64 = -0.0055;
const BF: f64 = 0.0019;
// Made-up trade terms: 30 million euros a leg.
const NOTIONAL: f64 = 30_000_000.0;

struct Desk {
    rates: MarketContext,
    market: MarketContext,
    eur: Currency,
    usd: Currency,
    gbp: Currency,
}

impl Desk {
    /// A three-month EUR `kind` on the notional, struck by `strike`.
    fn option(&self, kind: OptionKind, strike: Strike) -> FxOption {
        FxOption::new(self.eur, self.usd, NOTIONAL, kind, EXPIRY, DELIVERY, strike)
    }

    fn diagnostics(&self, option: &FxOption) -> Result<FxOptionDiagnostics> {
        Ok(self
            .market
            .priced(&option.risk_factors()?, |v| option.diagnostics(v))?)
    }

    fn npv(&self, option: &FxOption) -> Result<f64> {
        Ok(AnyInstrument::FxOption(option.clone()).npv(&self.market)?)
    }

    /// A one-expiry EUR/USD surface from its three quotes.
    fn smile(&self, atm: f64, rr: f64, bf: f64) -> Result<FxVolSurface> {
        Ok(FxVolSurface::new(
            CurrencyPair::new(self.eur, self.usd),
            DeltaConvention::Spot,
            MARKET_DATE,
            vec![(EXPIRY, FxVolSmile::from_quotes(atm, rr, bf)?)],
        )?)
    }
}

fn strategy(first: &FxOption, second: &FxOption) -> Result<AnyInstrument> {
    let pair = Straddle::new(
        AnyInstrument::FxOption(first.clone()),
        AnyInstrument::FxOption(second.clone()),
    )?;
    Ok(AnyInstrument::from(pair))
}

// --- 1. Mark the market and the smile ------------------------------------------
// The rates give each option its forward; the one-expiry surface its vol.
fn mark_the_market() -> Result<Desk> {
    let (eur, usd, gbp): (Currency, Currency, Currency) =
        (Currency::EUR, Currency::USD, Currency::GBP);
    let rates = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(eur, &quote_sheet(&[EUR_CLOSE])?)?
        .with_recipe_quotes(gbp, &quote_sheet(&[GBP_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?);
    let mut desk = Desk {
        market: rates.clone(),
        rates,
        eur,
        usd,
        gbp,
    };
    desk.market = desk.rates.clone().with_fx_vols(desk.smile(ATM, RR, BF)?);
    Ok(desk)
}

// --- 2. The ATM straddle at the delta-neutral strike ---------------------------
// Place the strike where the legs' spot deltas cancel, from the forward and the
// ATM vol. The straddle is no more than its two legs, so its value is theirs
// added; and at this strike the call's delta and the put's delta sum to zero:
// a straddle buyer starts with no view on direction.
fn atm_straddle(desk: &Desk) -> Result<(FxOption, f64, f64, AnyInstrument)> {
    let probe = desk.diagnostics(&desk.option(OptionKind::Call, Strike::Absolute(1.15)))?;
    let (forward, years) = (probe.forward, probe.expiry_years);
    let dns = atm_delta_neutral_strike(forward, ATM, years, DeltaConvention::Spot);
    let call = desk.option(OptionKind::Call, Strike::Absolute(dns));
    let put = desk.option(OptionKind::Put, Strike::Absolute(dns));
    let straddle = strategy(&call, &put)?;
    let legs = desk.npv(&call)? + desk.npv(&put)?;
    let net_delta = desk.diagnostics(&call)?.delta + desk.diagnostics(&put)?.delta;
    let value = straddle.npv(&desk.market)?;
    println!("forward {forward:.6}  DNS strike {dns:.6}");
    println!("ATM straddle {value:.2} USD; its legs {legs:.2}; net delta {net_delta:+.2e}");
    assert!((value - legs).abs() < 1e-9);
    assert!(
        dns > forward,
        "the delta-neutral strike sits above the forward"
    );
    assert!(net_delta.abs() < 1e-12);
    Ok((call, dns, value, straddle))
}

// --- 3. Quoted on one vol ------------------------------------------------------
// A strategy's quote is the one flat vol that reprices both legs to the
// package's value. Both legs of the DNS straddle read the ATM node, so the
// straddle quotes the ATM vol: that is what "ATM vol" means on an FX screen.
fn one_vol(desk: &Desk, straddle: &AnyInstrument) -> Result<()> {
    let straddle_vol = straddle.implied_vol(&desk.market, None)?;
    println!(
        "straddle quoted at {:.4}% (ATM {:.4}%)",
        straddle_vol * 100.0,
        ATM * 100.0
    );
    assert!((straddle_vol - ATM).abs() < 1e-8);
    Ok(())
}

// --- 4. The 25-delta strangle --------------------------------------------------
// The 25-delta put and the 25-delta call, each struck where its delta is 0.25
// on the smile, and confirmed at those strikes once dealt. Both are out of the
// money, so the strangle costs less than the straddle. Quoted on one vol it
// sits above ATM by about the butterfly: the wings are dearer than the centre,
// which is what the butterfly measures. Priced on a smile flat at that one
// vol, the strangle at its dealt strikes is worth what it was.
fn strangle(desk: &Desk, dns: f64, straddle_value: f64) -> Result<()> {
    let low = desk
        .diagnostics(&desk.option(OptionKind::Put, Strike::AtDelta(0.25)))?
        .strike;
    let high = desk
        .diagnostics(&desk.option(OptionKind::Call, Strike::AtDelta(0.25)))?
        .strike;
    let (put, call) = (
        desk.option(OptionKind::Put, Strike::Absolute(low)),
        desk.option(OptionKind::Call, Strike::Absolute(high)),
    );
    let strangle = strategy(&put, &call)?;
    let strangle_vol = strangle.implied_vol(&desk.market, None)?;
    let flat = desk
        .rates
        .clone()
        .with_fx_vols(desk.smile(strangle_vol, 0.0, 0.0)?);
    let wings = desk.npv(&put)? + desk.npv(&call)?;
    let value = strangle.npv(&desk.market)?;
    println!("25-delta strangle {low:.4}/{high:.4}: {value:.2} USD; its legs {wings:.2}");
    println!(
        "strangle quoted at {:.4}%: ATM + {:.1}bp (butterfly {:.1}bp)",
        strangle_vol * 100.0,
        (strangle_vol - ATM) * 1e4,
        BF * 1e4
    );
    assert!(low < dns && dns < high);
    assert!((value - wings).abs() < 1e-9);
    assert!(value < straddle_value);
    assert!(ATM < strangle_vol && strangle_vol < ATM + 2.0 * BF);
    assert!((strangle.npv(&flat)? - value).abs() < 1e-4);
    Ok(())
}

// --- 5. Legs on two pairs are refused ------------------------------------------
// A strategy's two options read one market: one pair, one smile, one quote.
// A EUR/USD call and a GBP/USD put are two trades, and booking them as one
// strategy is refused.
fn two_pairs_refused(desk: &Desk, call: &FxOption) {
    let cable_put = FxOption::new(
        desk.gbp,
        desk.usd,
        NOTIONAL,
        OptionKind::Put,
        EXPIRY,
        DELIVERY,
        Strike::Absolute(1.30),
    );
    let refused =
        strategy(call, &cable_put).expect_err("options on two pairs are not one strategy");
    println!("EUR/USD call with a GBP/USD put: {refused}");
}

fn main() -> Result<()> {
    let desk = mark_the_market()?;
    let (call, dns, straddle_value, straddle) = atm_straddle(&desk)?;
    one_vol(&desk, &straddle)?;
    strangle(&desk, dns, straddle_value)?;
    two_pairs_refused(&desk, &call);
    Ok(())
}
