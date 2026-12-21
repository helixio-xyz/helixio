//! A EUR/USD option quoted by its delta, at the 2 November 2026 close — the
//! Rust twin of `examples/python/fx/fx_option.py`, step for step on the same
//! verbs.
//!
//! What it is: a European FX option gives the right, on expiry, to exchange
//! the base currency for the quote currency at the strike, delivered on the
//! delivery date (expiry plus the spot lag).
//!
//! Convention: the interbank market quotes vols, not premiums, and names
//! options by delta: "the six-month 25-delta EUR call" is the call whose spot
//! delta is 0.25, its vol off the smile, which each expiry carries as three
//! quotes: ATM (the delta-neutral straddle), the 25-delta risk reversal (25C
//! less 25P) and the 25-delta butterfly (the wings' average over ATM). The
//! premium is Garman-Kohlhagen, Black-76 on the covered-interest-parity
//! forward to delivery, paid in dollars. EUR/USD delta is spot delta, premium
//! unadjusted.
//!
//! What it shows: 1. one statement to a market with its smile; 2. the smile
//! per expiry; 3. the 25-delta call resolves to its strike, at the 25C vol,
//! delta 0.25; 4. booked at that strike it prices the same; 5.
//! Garman-Kohlhagen and spot delta by hand; 6. put-call parity; 7. FX delta
//! and vega against bumps; 8. from expiry an option is the exercised forward.
//!   9. Compare digital, geometric Asian and quanto premiums by currency.
//!   10. Read the seasoned arithmetic Asian estimate and standard error.
//!
//! Market: `USD_SOFR_CLOSE`, `EUR_CLOSE` (made-up par closes) and `FX_SPOTS`
//! (made-up spots) from the shared market in `src/lib.rs`. The EUR/USD vol
//! quotes are made-up data for illustration, not a market record; so are the
//! trade terms.
//!
//! Run:  cargo run -p helixio-examples --example fx-fx_option

use helixio_examples::{EUR_CLOSE, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, fx_rates, quote_sheet};
use helixrs::Result;
use helixrs::trading::presets::{FX_DELTA, FX_VEGA, NPV};
use jiff::civil::{Date, date};
// `fx_delta` is the spelling the Python package gives the same function.
use helixrs::delta as fx_delta;
use helixrs::{
    AnyInstrument, Book, Currency, CurrencyPair, DeltaConvention, DeltaQuote, FxForward, FxOption,
    FxOptionDiagnostics, FxVolSmile, FxVolSurface, MarketContext, OptionKind, PricingRiskFactors,
    Scenario, Shift, ShiftType, Strike, black76, report_records,
};

// Made-up data for illustration, not a market record: the EUR/USD smile at
// one, three, six and twelve months, as (expiry, ATM vol, 25-delta risk
// reversal, 25-delta butterfly). The risk reversal is negative: euro puts are
// bid over euro calls, the usual skew when the market fears a weaker euro.
/// One expiry's smile quotes: (expiry, ATM vol, 25-delta RR, 25-delta BF).
type SmileRow = (Date, f64, f64, f64);

const EURUSD_SMILE: [SmileRow; 4] = [
    (date(2026, 12, 2), 0.0705, -0.0045, 0.0016),
    (date(2027, 2, 2), 0.0720, -0.0055, 0.0019),
    (date(2027, 5, 3), 0.0745, -0.0065, 0.0022),
    (date(2027, 11, 2), 0.0770, -0.0075, 0.0026),
];
// Made-up trade terms: a six-month 25-delta EUR call on 20 million euros,
// expiring Monday 3 May 2027 and delivering two business days later.
const NOTIONAL: f64 = 20_000_000.0;
const EXPIRY: Date = date(2027, 5, 3);
const DELIVERY: Date = date(2027, 5, 5);

struct Desk {
    market: MarketContext,
    surface: FxVolSurface,
    eur: Currency,
    usd: Currency,
}

impl Desk {
    /// A EUR `kind` on the notional for the six-month dates, struck by `strike`.
    fn option(&self, kind: OptionKind, strike: Strike) -> FxOption {
        FxOption::new(self.eur, self.usd, NOTIONAL, kind, EXPIRY, DELIVERY, strike)
    }

    /// What the option resolved to on the market: forward, strike, vol,
    /// signed delta and years to expiry.
    fn resolved(&self, option: &FxOption) -> Result<FxOptionDiagnostics> {
        Ok(self
            .market
            .priced(&option.risk_factors()?, |v| option.diagnostics(v))?)
    }
}

fn spot() -> f64 {
    FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .map(|(_, _, rate)| *rate)
        .expect("EUR/USD is on the sheet")
}

fn quote(spelling: &str) -> DeltaQuote {
    spelling.parse().expect("a delta quote")
}

// --- 1. Mark the market and the smile ------------------------------------------
// The rates and the spot give the forward; the surface gives the vol. One
// surface per pair, under the delta convention its quotes were made in.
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
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(eur, &quote_sheet(&[EUR_CLOSE])?)?
        .with_fx_rates(fx_rates(FX_SPOTS)?)
        .with_fx_vols(surface.clone());
    Ok(Desk {
        market,
        surface,
        eur,
        usd,
    })
}

// --- 2. Read the smile ---------------------------------------------------------
// Each expiry's three quotes become three node vols: 25P = ATM + BF - RR/2,
// 25C = ATM + BF + RR/2. So the risk reversal is the call wing less the put
// wing, and the butterfly how far the wings' average sits above ATM. The vol
// term structure rises with expiry here, as it usually does in a calm market.
fn read_the_smile(desk: &Desk) -> Result<()> {
    let view = desk.surface.view::<f64>();
    for &(expiry, _, rr, bf) in &EURUSD_SMILE {
        let at = expiry;
        let put = view.vol_at_quote(at, quote("25P"))?;
        let at_the_money = view.vol_at_quote(at, quote("ATM"))?;
        let call = view.vol_at_quote(at, quote("25C"))?;
        println!(
            "{at}  25P {:.4}%  ATM {:.4}%  25C {:.4}%",
            put * 100.0,
            at_the_money * 100.0,
            call * 100.0
        );
        assert!(
            ((call - put) - rr).abs() < 1e-15
                && (f64::midpoint(call, put) - at_the_money - bf).abs() < 1e-15
        );
    }
    let smile = desk.surface.smile(EXPIRY).expect("a stored smile");
    assert_eq!(smile.quotes(), &[quote("25P"), quote("ATM"), quote("25C")]);
    Ok(())
}

// --- 3. Book the 25-delta call by its delta ------------------------------------
// `delta=0.25` asks for the strike where the call's spot delta is 0.25 at the
// vol the smile reads there: a fixed point the pricer solves, since the vol
// depends on the strike and the strike on the vol. On a smile that quotes the
// 25C node, that is the node itself. A 25-delta call is out of the money, so
// its strike sits above the forward.
fn by_its_delta(desk: &Desk) -> Result<(FxOptionDiagnostics, f64)> {
    let call = desk.option(OptionKind::Call, Strike::AtDelta(0.25));
    let r = desk.resolved(&call)?;
    let npv = AnyInstrument::FxOption(call).npv(&desk.market)?;
    println!(
        "25-delta call: forward {:.6}  strike {:.6}  vol {:.4}%  delta {:.6}",
        r.forward,
        r.strike,
        r.vol * 100.0,
        r.delta
    );
    println!(
        "premium {npv:.2} USD = {:.2} USD pips per euro",
        npv / NOTIONAL * 1e4
    );
    assert!((r.delta - 0.25).abs() < 1e-9);
    assert!(
        (r.vol
            - desk
                .surface
                .view::<f64>()
                .vol_at_quote(EXPIRY, quote("25C"))?)
        .abs()
            < 1e-12
    );
    assert!(r.strike > r.forward, "a 25-delta call is out of the money");
    Ok((r, npv))
}

// --- 4. The same option at its strike ------------------------------------------
// Once dealt, a delta-quoted option is confirmed at an absolute strike. Booked
// at the strike the delta resolved to, it reads the same vol and is worth the
// same.
fn at_its_strike(desk: &Desk, strike: f64, npv: f64) -> Result<AnyInstrument> {
    let at_strike =
        AnyInstrument::FxOption(desk.option(OptionKind::Call, Strike::Absolute(strike)));
    println!(
        "booked at {strike:.6}: {:.2} USD",
        at_strike.npv(&desk.market)?
    );
    assert!((at_strike.npv(&desk.market)? - npv).abs() < 1e-6);
    Ok(at_strike)
}

// --- 5. Garman-Kohlhagen by hand -----------------------------------------------
// The premium is Black-76 on the forward to delivery, on the notional,
// discounted on the dollar curve to the delivery date (the day the premium's
// underlying exchange settles). The spot delta is the forward delta N(d1)
// scaled by the euro discount factor to delivery: what a spot hedge needs.
fn by_hand(desk: &Desk, r: &FxOptionDiagnostics, npv: f64) -> Result<f64> {
    let p_usd = desk.market.discount_factor(desk.usd, desk.usd, DELIVERY)?;
    let p_eur = desk.market.discount_factor(desk.eur, desk.eur, DELIVERY)?;
    let by_hand =
        NOTIONAL * p_usd * black76(r.forward, r.strike, r.vol, r.expiry_years, OptionKind::Call)?;
    let spot_delta = fx_delta(
        r.forward,
        r.strike,
        r.vol,
        r.expiry_years,
        p_eur,
        DeltaConvention::Spot,
        OptionKind::Call,
    );
    println!("by hand {by_hand:.2} USD; spot delta {spot_delta:.6}");
    assert!((npv - by_hand).abs() < 1e-6);
    assert!((spot_delta - r.delta).abs() < 1e-12);
    Ok(p_usd)
}

// --- 6. Put-call parity --------------------------------------------------------
// Long a call and short a put at one strike is a forward bought at that strike,
// whatever the vol: C - P = (F - K) x N x P_USD(delivery).
fn put_call_parity(desk: &Desk, r: &FxOptionDiagnostics, npv: f64, p_usd: f64) -> Result<()> {
    let put = AnyInstrument::FxOption(desk.option(OptionKind::Put, Strike::Absolute(r.strike)));
    let parity = (r.forward - r.strike) * NOTIONAL * p_usd;
    let difference = npv - put.npv(&desk.market)?;
    println!("call - put {difference:.2}  forward at the strike {parity:.2}");
    assert!((difference - parity).abs() < 1e-6);
    Ok(())
}

// --- 7. Delta and vega against bumps -------------------------------------------
// The report's FX delta is in euros per unit of EUR/USD: the option's delta on
// the notional, carried from today's rate to the quoted spot (whose date is
// two days later). Its vega is dollars per vol point. A bump re-reads the
// smile: the spot moves the forward, and the smile's node strikes move with it
// (they sit at deltas), so the bumped delta includes the smile's slope and
// differs by a little; a parallel vol bump moves every node alike and agrees
// closely.
fn delta_and_vega(desk: &Desk, at_strike: AnyInstrument, delta: f64) -> Result<()> {
    let as_of = MARKET_DATE;
    let book = Book::new()
        .add("EURUSD-25C", at_strike, 1.0)
        .attach_market(desk.market.clone());
    let report = report_records(&book.report(&[NPV, FX_DELTA, FX_VEGA], as_of)?);
    println!("{report}");
    let (measures, values) = (
        report["measure"].text().expect("text"),
        report["value"].numbers().expect("numbers"),
    );
    let row = |name: &str| {
        (0..report.len())
            .find(|&i| measures[i] == name)
            .map(|i| values[i])
            .expect("a report row")
    };
    let (fx_delta_row, fx_vega_row) = (row("FX_DELTA"), row("FX_VEGA"));
    let today =
        desk.market
            .fx_rate_today(CurrencyPair::new(desk.eur, desk.usd), desk.eur, desk.usd)?;
    assert!((fx_delta_row - NOTIONAL * delta * today / spot()).abs() < 1e-6 * NOTIONAL);
    let npv_under =
        |scenario: Scenario| -> Result<f64> { Ok(book.under(&scenario, as_of)?.npv(as_of)?) };
    let h = 1e-4;
    let spot_bumped =
        (npv_under(Scenario::new("up").shift("fx(EUR/USD)".parse::<helixrs::Selector>()?, h))?
            - npv_under(
                Scenario::new("down").shift("fx(EUR/USD)".parse::<helixrs::Selector>()?, -h),
            )?)
            / (2.0 * h * spot());
    let vol_leg = |label: &str, amount: f64| -> Result<Scenario> {
        Ok(Scenario::new(label).with_shift_type(
            "fx_vol(EUR/USD)".parse::<helixrs::Selector>()?,
            Shift::Parallel(amount),
            ShiftType::Absolute,
        ))
    };
    let vol_bumped =
        (npv_under(vol_leg("vol up", 0.001)?)? - npv_under(vol_leg("vol down", -0.001)?)?) / 0.2;
    println!(
        "spot bump {spot_bumped:.0} against {fx_delta_row:.0}; vol bump {vol_bumped:.2} against {fx_vega_row:.2}"
    );
    assert!(
        (spot_bumped - fx_delta_row).abs() < 0.05 * fx_delta_row,
        "the smile's slope, a few percent"
    );
    assert!((vol_bumped - fx_vega_row).abs() < 0.02 * fx_vega_row);
    Ok(())
}

// --- 8. From expiry an option is the exercised forward -------------------------
// A call struck at 1.1200 expired at today's cut, in the money. It has been
// exercised: the holder now owns euros at 1.1200 for delivery on the spot date,
// which is a forward at the strike and is marked as one.
fn exercised_forward(desk: &Desk) -> Result<()> {
    let delivery = date(2026, 11, 4);
    let expired = AnyInstrument::FxOption(FxOption::new(
        desk.eur,
        desk.usd,
        NOTIONAL,
        OptionKind::Call,
        MARKET_DATE,
        delivery,
        Strike::Absolute(1.1200),
    ));
    let exercised = AnyInstrument::FxForward(FxForward::new(
        desk.eur, desk.usd, NOTIONAL, 1.1200, delivery,
    ));
    let (expired_npv, exercised_npv) = (expired.npv(&desk.market)?, exercised.npv(&desk.market)?);
    println!("expired call {expired_npv:.2}; the forward at its strike {exercised_npv:.2}");
    assert!((expired_npv - exercised_npv).abs() < 1e-6);
    Ok(())
}

fn main() -> Result<()> {
    let desk = mark_the_market()?;
    read_the_smile(&desk)?;
    let (resolved, npv) = by_its_delta(&desk)?;
    let at_strike = at_its_strike(&desk, resolved.strike, npv)?;
    let p_usd = by_hand(&desk, &resolved, npv)?;
    put_call_parity(&desk, &resolved, npv, p_usd)?;
    delta_and_vega(&desk, at_strike, resolved.delta)?;
    exercised_forward(&desk)?;

    // --- 9. Digital, geometric Asian and quanto payoffs ---
    let gbp = Currency::new("GBP")?;
    let market = desk.market.clone().with_discount(
        helixrs::CollateralSpec::from(gbp),
        helixrs::Curve::flat(MARKET_DATE, 0.03, helixrs::DayCountFraction::Act365Fixed)?,
    );
    let value = |payoff| -> Result<f64> {
        let exotic = helixrs::FxExotic::new(
            desk.eur,
            desk.usd,
            NOTIONAL,
            OptionKind::Call,
            EXPIRY,
            1.16,
            payoff,
        )?;
        Ok(AnyInstrument::from(exotic).npv(&market)?)
    };
    let fx_digital = || value(helixrs::FxPayoff::Digital);
    let fx_geometric_asian = || value(helixrs::FxPayoff::GeometricAsian);
    let fx_quanto = || {
        value(helixrs::FxPayoff::Quanto {
            settlement: gbp,
            conversion: 0.75,
            cross_vol: 0.10,
            correlation: -0.25,
        })
    };
    println!(
        "digital USD {:.2} Asian USD {:.2} quanto GBP {:.2}",
        fx_digital()?,
        fx_geometric_asian()?,
        fx_quanto()?
    );

    // --- 10. Seasoned arithmetic Asian ---
    let report = helixrs::analytics::fx_paths::fx_path_risk(
        "arithmetic",
        1.1,
        1.09,
        &[0.25, 0.5, 0.75],
        0.04,
        0.02,
        0.12,
        false,
        &[1.08],
        None,
        None,
        None,
        0.,
        8192,
        42,
        0.01,
    )?;
    println!(
        "Asian price {:.6} standard error {:.6}",
        report["estimate"].numbers().unwrap()[0],
        report["stderr"].numbers().unwrap()[0]
    );
    Ok(())
}
