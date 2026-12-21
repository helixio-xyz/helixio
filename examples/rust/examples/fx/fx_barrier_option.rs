//! EUR/USD barrier options, a recorded exercise and a vanna-volga price in 7
//! steps — the Rust twin of `examples/python/fx/fx_barrier_option.py`, step
//! for step on the same verbs.
//!
//! What it is: a barrier option is a vanilla FX option with a condition on the
//! path spot takes before expiry. A knock-out dies, worth nothing, the first
//! time spot touches the barrier; a knock-in only comes alive at that first
//! touch. Both are cheaper than the vanilla. The same booked option also
//! carries a recorded exercise decision once it has expired, and a
//! vanna-volga smile price in place of the surface's own vol.
//!
//! Convention: barriers are continuous, pay no rebate, and are stated like the
//! strike, in dollars per euro. Supply a lower level, an upper level or both;
//! a double barrier triggers at the first touch of either. A touch seen before
//! today is trade history, recorded as `already_touched`. The barrier is
//! priced at one flat vol: the surface's vol at the strike, or the ATM vol with a
//! vanna-volga correction. Vanna-volga prices off three quotes of the expiry
//! (25-delta put, ATM, 25-delta call): the flat ATM price plus the cost of the
//! three vanillas that hedge the trade's vega, vanna and volga.
//!
//! What it shows: 1. one statement to a market with its smile; 2. the vanilla
//! EUR call, rebuilt by hand; 3. a knock-out and a knock-in on one barrier sum
//! to the vanilla; 4. a barrier far from spot: the knock-out is the vanilla,
//! the knock-in is worth nothing; 5. a barrier already touched: the knock-out
//! is dead, the knock-in is the vanilla; 6. a recorded exercise turns an
//! expired option into the exchange at its strike, a recorded lapse into
//! nothing; 7. the vanna-volga price against the surface price: equal at the
//! quoted nodes, below between them, above beyond the wings.
//!
//! Limitations: the exercise decision records what happened to an expired
//! option; it does not make the option American, and it is refused before
//! expiry. Barriers and vanna-volga need a physically settled European option.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS`
//! (made-up spots) from the shared market in `src/lib.rs`. The EUR/USD vol
//! quotes are made-up data for illustration, not a market record; so are the
//! trade terms and the barrier levels.
//!
//! Run:  cargo run -p helixio-examples --example fx-fx_barrier_option

use helixio_examples::{EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, fx_rates, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, BarrierAction, CollateralSpec, Currency, CurrencyPair, DeltaConvention,
    FxBarrier, FxForward, FxOption, FxOptionDiagnostics, FxVolSmile, FxVolSurface, MarketContext,
    OptionKind, PricingRiskFactors, Strike, black76, market_data_needs,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: the EUR/USD smile at
// one, three, six and twelve months, as (expiry, ATM vol, 25-delta risk
// reversal, 25-delta butterfly). Euro puts are bid over euro calls (RR < 0).
/// One expiry's smile quotes: (expiry, ATM vol, 25-delta RR, 25-delta BF).
type SmileRow = (Date, f64, f64, f64);

const EURUSD_SMILE: [SmileRow; 4] = [
    (date(2026, 12, 2), 0.0705, -0.0045, 0.0016),
    (date(2027, 2, 2), 0.0720, -0.0055, 0.0019),
    (date(2027, 5, 3), 0.0745, -0.0065, 0.0022),
    (date(2027, 11, 2), 0.0770, -0.0075, 0.0026),
];
// Made-up trade terms: a six-month EUR call on 20 million euros struck at
// 1.1500, expiring Monday 3 May 2027 and delivering two business days later.
const NOTIONAL: f64 = 20_000_000.0;
const STRIKE: f64 = 1.1500;
const EXPIRY: Date = date(2027, 5, 3);
const DELIVERY: Date = date(2027, 5, 5);
// Made-up barrier levels, and a ladder of upper levels walking away from spot.
const UPPER: f64 = 1.2000;
const LOWER: f64 = 1.1000;
const LADDER: [f64; 6] = [1.1800, 1.2000, 1.2500, 1.3000, 1.4000, 1.6000];
// A call that expired at today's cut, in and out of the money.
const SPOT_DATE: Date = date(2026, 11, 4);
const EXPIRED_STRIKES: [f64; 2] = [1.1200, 1.1500];

struct Desk {
    market: MarketContext,
    eur: Currency,
    usd: Currency,
}

impl Desk {
    /// A EUR `kind` on the notional for the six-month dates, struck by `strike`.
    fn option(&self, kind: OptionKind, strike: Strike) -> FxOption {
        let (expiry, delivery) = (EXPIRY, DELIVERY);
        FxOption::new(self.eur, self.usd, NOTIONAL, kind, expiry, delivery, strike)
    }

    fn npv(&self, option: &FxOption) -> Result<f64> {
        Ok(AnyInstrument::FxOption(option.clone()).npv(&self.market)?)
    }

    /// What the option resolved to on the market: forward, strike, vol.
    fn diagnostics(&self, option: &FxOption) -> Result<FxOptionDiagnostics> {
        Ok(self
            .market
            .priced(&option.risk_factors()?, |v| option.diagnostics(v))?)
    }

    /// The value of `option` behind a barrier at `lower` and/or `upper`.
    fn barrier(
        &self,
        option: &FxOption,
        action: BarrierAction,
        (lower, upper): (Option<f64>, Option<f64>),
        already_touched: bool,
    ) -> Result<f64> {
        self.npv(&option.clone().with_fx_barrier(FxBarrier {
            lower,
            upper,
            action,
            already_touched,
        })?)
    }
}

/// Whether the instrument declares a need for the EUR/USD vol surface.
fn needs_vol(option: &FxOption) -> Result<bool> {
    let needs = market_data_needs(&AnyInstrument::FxOption(option.clone()))?.needs();
    Ok(needs.iter().any(|(k, v)| k == "fx_vol" && v == "EURUSD"))
}

// --- 1. Mark the market and the smile ------------------------------------------
// The rates and the spot give the forward, the surface gives the vol. Spot
// sits between the two barrier levels, so neither has been touched today.
fn mark_the_market() -> Result<Desk> {
    let (eur, usd): (Currency, Currency) = (Currency::EUR, Currency::USD);
    let smiles = EURUSD_SMILE
        .iter()
        .map(|&(expiry, atm, rr, bf)| Ok((expiry, FxVolSmile::from_quotes(atm, rr, bf)?)))
        .collect::<Result<Vec<_>>>()?;
    let surface = FxVolSurface::new(
        CurrencyPair::new(eur, usd),
        DeltaConvention::Spot,
        MARKET_DATE,
        smiles,
    )?;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(CollateralSpec::from(usd), &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(CollateralSpec::from(eur), &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?)
        .with_fx_vols(surface);
    let today = market.fx_rate_today(CurrencyPair::new(eur, usd), eur, usd)?;
    println!("EUR/USD today {today:.6}; barriers at {LOWER:.4} and {UPPER:.4}");
    assert!(LOWER < today && today < UPPER);
    Ok(Desk { market, eur, usd })
}

// --- 2. Book the vanilla call --------------------------------------------------
// The reference: the right to buy 20 million euros at 1.1500 in six months.
// Its premium is Black-76 on the forward to delivery at the smile's vol for
// the strike, discounted on the dollar curve. Every barrier below is a piece
// of this option.
fn vanilla_call(desk: &Desk) -> Result<(FxOption, f64)> {
    let call = desk.option(OptionKind::Call, Strike::Absolute(STRIKE));
    let d = desk.diagnostics(&call)?;
    let vanilla = desk.npv(&call)?;
    let p_usd = desk.market.discount_factor(desk.usd, desk.usd, DELIVERY)?;
    let by_hand =
        NOTIONAL * p_usd * black76(d.forward, STRIKE, d.vol, d.expiry_years, OptionKind::Call)?;
    println!(
        "vanilla call: forward {:.6}  vol {:.4}%  premium {vanilla:.2} USD",
        d.forward,
        d.vol * 100.0
    );
    assert!((vanilla - by_hand).abs() < 1e-6);
    Ok((call, vanilla))
}

// --- 3. Knock-out plus knock-in is the vanilla ---------------------------------
// On any path spot either touches the barrier or it does not, so exactly one
// of the pair is alive at expiry: together they pay what the vanilla pays.
// The up-and-out call is very cheap, because the barrier kills it exactly
// where a call is worth most; the down-and-out keeps nearly all the value,
// because a call that has fallen to 1.1000 had little left to lose.
fn out_plus_in(desk: &Desk, call: &FxOption, vanilla: f64) -> Result<f64> {
    for (label, levels) in [
        ("up 1.2000", (None, Some(UPPER))),
        ("down 1.1000", (Some(LOWER), None)),
        ("double 1.1000/1.2000", (Some(LOWER), Some(UPPER))),
    ] {
        let out = desk.barrier(call, BarrierAction::KnockOut, levels, false)?;
        let into = desk.barrier(call, BarrierAction::KnockIn, levels, false)?;
        println!(
            "{label}: knock-out {out:.2} + knock-in {into:.2} = {:.2}",
            out + into
        );
        assert!(0.0 < out && out < vanilla && 0.0 < into && into < vanilla);
        assert!((out + into - vanilla).abs() < 1e-6);
    }
    let up_out = desk.barrier(call, BarrierAction::KnockOut, (None, Some(UPPER)), false)?;
    assert!(up_out < desk.barrier(call, BarrierAction::KnockOut, (Some(LOWER), None), false)?);
    Ok(up_out)
}

// --- 4. A barrier far from spot ------------------------------------------------
// Move the upper barrier away and the chance of a touch fades: the knock-out
// climbs to the vanilla and the knock-in falls to nothing. At 1.6000, forty
// percent above spot at seven percent vol, the barrier no longer matters.
fn far_from_spot(desk: &Desk, call: &FxOption, vanilla: f64) -> Result<()> {
    let (mut out, mut into) = (0.0, 0.0);
    for level in LADDER {
        let previous = out;
        out = desk.barrier(call, BarrierAction::KnockOut, (None, Some(level)), false)?;
        into = desk.barrier(call, BarrierAction::KnockIn, (None, Some(level)), false)?;
        println!("upper {level:.4}: knock-out {out:.2}  knock-in {into:.2}");
        assert!(out > previous, "a further barrier is touched less often");
    }
    assert!((out - vanilla).abs() < 1.0 && into < 1.0);
    Ok(())
}

// --- 5. A barrier already touched ----------------------------------------------
// A touch is permanent. Once spot has traded at the barrier the knock-out is
// dead and the knock-in is the vanilla, wherever spot is today. The market
// cannot tell the pricer that: the touch is trade history, booked as `already_touched`.
fn already_touched(desk: &Desk, call: &FxOption, vanilla: f64) -> Result<()> {
    let dead = desk.barrier(call, BarrierAction::KnockOut, (None, Some(UPPER)), true)?;
    let alive = desk.barrier(call, BarrierAction::KnockIn, (None, Some(UPPER)), true)?;
    println!("after a touch of {UPPER:.4}: knock-out {dead:.2}  knock-in {alive:.2}");
    assert!(dead == 0.0 && (alive - vanilla).abs() < 1e-6);
    Ok(())
}

// --- 6. Record the exercise ----------------------------------------------------
// From expiry to delivery an undecided option is marked at its intrinsic value
// on today's forward. But the holder decided at the cut, and spot has moved
// since. A recorded exercise is a commitment to exchange at the strike, a
// forward that can be worth less than nothing; a recorded lapse is nothing,
// however far in the money spot goes afterwards. Neither needs a vol any more.
fn record_the_exercise(desk: &Desk) -> Result<()> {
    let (cut, delivery) = (MARKET_DATE, SPOT_DATE);
    let mut forward = 0.0;
    for strike in EXPIRED_STRIKES {
        let expired = FxOption::new(
            desk.eur,
            desk.usd,
            NOTIONAL,
            OptionKind::Call,
            cut,
            delivery,
            Strike::Absolute(strike),
        );
        let exercised = expired.clone().with_exercise_decision(true)?;
        let lapsed = expired.clone().with_exercise_decision(false)?;
        forward = AnyInstrument::FxForward(FxForward::new(
            desk.eur, desk.usd, NOTIONAL, strike, delivery,
        ))
        .npv(&desk.market)?;
        let (undecided, taken, left) = (
            desk.npv(&expired)?,
            desk.npv(&exercised)?,
            desk.npv(&lapsed)?,
        );
        println!(
            "expired at {strike:.4}: undecided {undecided:.2}  exercised {taken:.2}  lapsed {left:.2}"
        );
        assert!((taken - forward).abs() < 1e-6);
        assert!((undecided - forward.max(0.0)).abs() < 1e-6 && left == 0.0);
        assert!(needs_vol(&expired)? && !needs_vol(&exercised)?);
    }
    assert!(
        forward < 0.0,
        "exercising the 1.1500 call below the strike costs money"
    );
    Ok(())
}

// --- 7. Vanna-volga against the surface ----------------------------------------
// Vanna-volga starts from the flat ATM price and adds what the market charges,
// over ATM vol, for the three quoted vanillas that hedge the trade's vega,
// vanna and volga. At a quoted node it returns the market price. Elsewhere it
// draws a smooth curve through the three quotes, where this surface joins
// them with straight lines in log-moneyness and stays flat beyond the wings.
// A chord of a convex smile lies above the curve, so between nodes the
// vanna-volga price is lower; beyond a wing the curve keeps rising, so it is
// higher. The same correction is applied to a barrier, and the pair still
// sums to the vanilla.
fn vanna_volga(desk: &Desk, call: &FxOption, up_out: f64) -> Result<()> {
    for (label, kind) in [("put", OptionKind::Put), ("call", OptionKind::Call)] {
        let node = desk.option(kind, Strike::AtDelta(0.25));
        let strike = desk.diagnostics(&node)?.strike;
        let at_node = desk.option(kind, Strike::Absolute(strike));
        let gap = (desk.npv(&at_node.clone().with_vanna_volga()?)? - desk.npv(&at_node)?).abs();
        println!("25-delta {label} at {strike:.6}: vanna-volga within {gap:.2} USD");
        assert!(gap < 0.005 && 1.1000 < strike && strike < 1.2000);
    }
    for (label, kind, strike) in [
        ("put", OptionKind::Put, 1.1000),
        ("call", OptionKind::Call, 1.1500),
        ("call", OptionKind::Call, 1.2000),
    ] {
        let plain = desk.option(kind, Strike::Absolute(strike));
        let surface = desk.npv(&plain)?;
        let difference = desk.npv(&plain.with_vanna_volga()?)? - surface;
        println!(
            "{label} at {strike:.4}: surface {surface:.2}  vanna-volga less surface {difference:.2}"
        );
        assert!(
            (difference < 0.0) == (strike == STRIKE),
            "below between the nodes, above beyond them"
        );
    }
    let smile = call.clone().with_vanna_volga()?;
    let out = desk.barrier(&smile, BarrierAction::KnockOut, (None, Some(UPPER)), false)?;
    let into = desk.barrier(&smile, BarrierAction::KnockIn, (None, Some(UPPER)), false)?;
    println!(
        "vanna-volga up 1.2000: knock-out {out:.2} + knock-in {into:.2} = {:.2}",
        out + into
    );
    assert!((out + into - desk.npv(&smile)?).abs() < 1e-6 && out != up_out);
    Ok(())
}

fn main() -> Result<()> {
    let desk = mark_the_market()?;
    let (call, vanilla) = vanilla_call(&desk)?;
    let up_out = out_plus_in(&desk, &call, vanilla)?;
    far_from_spot(&desk, &call, vanilla)?;
    already_touched(&desk, &call, vanilla)?;
    record_the_exercise(&desk)?;
    vanna_volga(&desk, &call, up_out)
}
