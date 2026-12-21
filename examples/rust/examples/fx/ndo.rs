//! A USD/INR non-deliverable option at the 2 November 2026 close — the Rust
//! twin of `examples/python/fx/ndo.py`, step for step on the same verbs.
//!
//! What it is: an FX option on a currency that cannot be delivered offshore,
//! settled in cash in dollars. A USD call/INR put pays, if the RBI reference
//! rate fixes above the strike, the difference on the notional converted into
//! dollars at that same fixing. No rupee changes hands.
//!
//! Convention: the `INR-USD-NDO` template drafts from the NDF terms: expiry on
//! the NDF fixing date for the tenor, two Mumbai business days before
//! settlement. Notional in dollars, strike in rupees per dollar; a call pays
//! N x max(fixing - K, 0) / fixing dollars. The option reads the offshore
//! forward (rupees under dollar collateral, from NDF outrights) and the pair's
//! ATM / risk reversal / butterfly smile. USD/INR risk reversals are positive:
//! dollar calls are bid.
//!
//! What it shows: 1. the NDF market and the smile; 2. a three-month call from
//! its template, on the NDF's fixing and the offshore forward; 3. its value by
//! hand; 4. the deliverable option is another trade; 5. call − put = the NDF;
//! 6. once the fixing prints the payoff is pinned.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The rupee curves, outrights, spot, smile and RBI print are
//! made-up data for illustration, not a market record; so are the trade terms.
//!
//! Run:  cargo run -p helixio-examples --example fx-ndo

use helixio_examples::{MARKET_DATE, Prints, Sheet, USD_SOFR_CLOSE, fixings, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, AnyTemplate, CollateralSpec, Currency, CurrencyPair, DeltaConvention, FxOption,
    FxOptionDiagnostics, FxRates, FxVolSmile, FxVolSurface, MarketContext, OptionKind, Period,
    PricingRiskFactors, Strike, black76, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: USD/INR spot, the onshore
// MIBOR OIS curve, the offshore NDF outrights, the smile as (expiry, ATM vol,
// 25-delta risk reversal, 25-delta butterfly), and the RBI reference rate of
// Friday 30 October.
const USD_INR_SPOT: f64 = 88.40;
const INR_ONSHORE: Sheet = &[
    ("INR-MIBOR-OIS", "1Y", 0.0565),
    ("INR-MIBOR-OIS", "2Y", 0.0572),
    ("INR-MIBOR-OIS", "5Y", 0.0590),
];
const INR_OFFSHORE: Sheet = &[
    ("INR-USD-NDF", "1M", 88.58),
    ("INR-USD-NDF", "3M", 88.93),
    ("INR-USD-NDF", "6M", 89.46),
    ("INR-USD-NDF", "1Y", 90.52),
    ("INR-USD-NDF", "2Y", 92.60),
];
/// One expiry's smile quotes: (expiry, ATM vol, 25-delta RR, 25-delta BF).
type SmileRow = (Date, f64, f64, f64);
const USDINR_SMILE: [SmileRow; 4] = [
    (date(2026, 12, 2), 0.0420, 0.0060, 0.0018),
    (date(2027, 2, 2), 0.0450, 0.0070, 0.0021),
    (date(2027, 5, 4), 0.0480, 0.0080, 0.0024),
    (date(2027, 11, 2), 0.0510, 0.0090, 0.0027),
];
const RBI_PRINT: Prints = &[("FX-USDINR", date(2026, 10, 30), 88.31)];

// Made-up trade terms: a three-month USD call/INR put on 10 million dollars
// struck at 89.50, settling Thursday 4 February 2027 (three months from spot).
const NOTIONAL: f64 = 10_000_000.0;
const STRIKE: f64 = 89.50;
const SETTLES: Date = date(2027, 2, 4);

struct Desk {
    market: MarketContext,
    usd: Currency,
    inr: Currency,
}

impl Desk {
    /// What the option resolved to: forward, strike, vol and years to expiry.
    fn resolved(&self, option: &FxOption) -> Result<FxOptionDiagnostics> {
        Ok(self
            .market
            .priced(&option.risk_factors()?, |v| option.diagnostics(v))?)
    }
}

fn three_months() -> Result<Period> {
    Ok("3M".parse()?)
}

// --- 1. The NDF market and the smile -------------------------------------------
// Dollars from the SOFR close; rupees onshore from MIBOR swaps and offshore,
// under dollar collateral, from the NDF outrights; the spot; and one smile per
// expiry for the pair.
fn the_market() -> Result<Desk> {
    let (usd, inr): (Currency, Currency) = (Currency::USD, Currency::INR);
    let pair = CurrencyPair::new(usd, inr);
    let smiles = USDINR_SMILE
        .iter()
        .map(|&(expiry, atm, rr, bf)| Ok((expiry, FxVolSmile::from_quotes(atm, rr, bf)?)))
        .collect::<Result<Vec<_>>>()?;
    let market = MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_recipe_quotes(inr, &quote_sheet(&[INR_ONSHORE])?)?
        .with_fx_rates(FxRates::from_quotes(&[(pair, USD_INR_SPOT)])?)
        .with_recipe_quotes(
            "INR-CSA-USD".parse::<CollateralSpec>()?,
            &quote_sheet(&[INR_OFFSHORE])?,
        )?
        .with_fx_vols(FxVolSurface::new(
            pair,
            DeltaConvention::Spot,
            MARKET_DATE,
            smiles,
        )?);
    println!("market holds: {:?}", market.contents());
    Ok(Desk { market, usd, inr })
}

// --- 2. Draft from the template ------------------------------------------------
// The NDO template drafts from the NDF terms: the three-month option expires
// on the fixing date of the three-month NDF and settles on its value date. It
// needs one input from the past, that fixing. Its forward is the offshore
// forward to the settlement date: the 3M outright on the sheet.
fn draft(desk: &Desk, ndo: &AnyTemplate) -> Result<(FxOption, FxOptionDiagnostics)> {
    let close = MARKET_DATE;
    let call = ndo.ndo(close, three_months()?, NOTIONAL, STRIKE, OptionKind::Call)?;
    let needed = AnyInstrument::FxOption(call.clone()).fixings_needed(SETTLES);
    let [(fixing_key, fixing_date)] = needed.as_slice() else {
        panic!("an NDO reads one fixing, not {needed:?}")
    };
    let r = desk.resolved(&call)?;
    println!(
        "fixes {fixing_key} on {fixing_date}; offshore forward {:.4}, vol {:.4}%",
        r.forward,
        r.vol * 100.0
    );
    let ndf_fixing = AnyInstrument::FxForward(template("INR-USD-NDF")?.ndf(
        close,
        three_months()?,
        NOTIONAL,
        STRIKE,
        false,
    )?);
    assert_eq!(
        needed,
        ndf_fixing.fixings_needed(SETTLES),
        "the NDF's fixing"
    );
    let quoted = INR_OFFSHORE
        .iter()
        .find(|(_, tenor, _)| *tenor == "3M")
        .map(|(_, _, rate)| *rate)
        .expect("a 3M outright");
    assert!((r.forward - quoted).abs() < 1e-6);
    assert!((r.strike - STRIKE).abs() < f64::EPSILON);
    Ok((call, r))
}

// --- 3. Its value by hand ------------------------------------------------------
// In rupees per dollar of notional the call is worth Black-76 on the offshore
// forward. The payoff is converted into dollars at the fixing itself, and on
// the offshore forward that conversion is division by the forward: so the
// dollar value is N x Black76(F, K, vol, t) / F, discounted on the dollar curve
// to the settlement date.
fn by_hand(desk: &Desk, call: &FxOption, r: &FxOptionDiagnostics) -> Result<f64> {
    let p_usd = desk.market.discount_factor(desk.usd, desk.usd, SETTLES)?;
    let npv = AnyInstrument::FxOption(call.clone()).npv(&desk.market)?;
    let by_hand =
        NOTIONAL * p_usd * black76(r.forward, r.strike, r.vol, r.expiry_years, OptionKind::Call)?
            / r.forward;
    println!("USD call 89.50: {npv:.2} USD (by hand {by_hand:.2})");
    assert!((npv - by_hand).abs() < 1e-6);
    Ok(npv)
}

// --- 4. The deliverable option is another trade --------------------------------
// A deliverable USD call on the same dates exchanges rupees, so it reads the
// onshore forward (the MIBOR curve), values in rupees, its quote currency, and
// is worth something else, even converted into dollars at today's rate. The
// gap is the onshore-offshore basis the NDF market exists to price.
fn deliverable(desk: &Desk, call: &FxOption, r: &FxOptionDiagnostics, npv: f64) -> Result<()> {
    let terms = FxOption::new(
        desk.usd,
        desk.inr,
        NOTIONAL,
        OptionKind::Call,
        call.expiry,
        SETTLES,
        Strike::Absolute(STRIKE),
    );
    let onshore = desk.resolved(&terms)?.forward;
    let value = AnyInstrument::FxOption(terms).npv(&desk.market)?;
    let today =
        desk.market
            .fx_rate_today(CurrencyPair::new(desk.usd, desk.inr), desk.usd, desk.inr)?;
    let in_dollars = value / today;
    println!("deliverable: onshore forward {onshore:.4}, {value:.0} INR (~{in_dollars:.0} USD)");
    assert!((onshore - r.forward).abs() > 0.01);
    assert!((in_dollars - npv).abs() > 1.0);
    Ok(())
}

// --- 5. Call less put is the NDF -----------------------------------------------
// Long the call and short the put at one strike pays N x (fixing - K) / fixing
// dollars whatever the fixing: the NDF struck at K. All three settle and value
// in dollars, so the two sides compare as they stand.
fn call_less_put(desk: &Desk, ndo: &AnyTemplate, npv: f64) -> Result<()> {
    let close = MARKET_DATE;
    let put = AnyInstrument::FxOption(ndo.ndo(
        close,
        three_months()?,
        NOTIONAL,
        STRIKE,
        OptionKind::Put,
    )?);
    let ndf = AnyInstrument::FxForward(template("INR-USD-NDF")?.ndf(
        close,
        three_months()?,
        NOTIONAL,
        STRIKE,
        false,
    )?);
    let (difference, ndf_npv) = (npv - put.npv(&desk.market)?, ndf.npv(&desk.market)?);
    println!("call - put {difference:.2}; NDF at {STRIKE} {ndf_npv:.2}");
    assert!((difference - ndf_npv).abs() < 1e-6);
    Ok(())
}

// --- 6. Pinned once the fixing prints ------------------------------------------
// A one-month 88.00 call and put fixed on Friday 30 October and settle on
// Tuesday 3 November. Without the print they refuse to value. With it the
// exercise decision is made: the rupee fixed weaker than 88.00, so the call
// pays N x (88.31 - 88.00) / 88.31 dollars, discounted a day, and the put
// expired worthless.
fn pinned_after_fixing(desk: &Desk) -> Result<()> {
    let (_, fixed_on, print) = RBI_PRINT[0];
    let settles = date(2026, 11, 3);
    let fixed_option = |kind: OptionKind| -> Result<AnyInstrument> {
        Ok(AnyInstrument::FxOption(
            FxOption::new(
                desk.usd,
                desk.inr,
                NOTIONAL,
                kind,
                fixed_on,
                settles,
                Strike::Absolute(88.00),
            )
            .cash_settled("FX-USDINR", fixed_on, desk.usd)?,
        ))
    };
    let refused = fixed_option(OptionKind::Call)?
        .npv(&desk.market)
        .expect_err("an NDO past its fixing must refuse to value without the print");
    println!("without the print: {refused}");
    let fixed = desk.market.clone().with_fixings(fixings(&[RBI_PRINT])?);
    let pinned = fixed_option(OptionKind::Call)?.npv(&fixed)?;
    let put = fixed_option(OptionKind::Put)?.npv(&fixed)?;
    let intrinsic = NOTIONAL * (print - 88.00) / print
        * desk.market.discount_factor(desk.usd, desk.usd, settles)?;
    println!("fixed at {print}: call {pinned:.2} (intrinsic {intrinsic:.2}), put {put:.2}");
    assert!((pinned - intrinsic).abs() < 1e-6);
    assert_eq!(put, 0.0);
    Ok(())
}

fn main() -> Result<()> {
    let desk = the_market()?;
    let ndo = template("INR-USD-NDO")?;
    let (call, resolved) = draft(&desk, &ndo)?;
    let npv = by_hand(&desk, &call, &resolved)?;
    deliverable(&desk, &call, &resolved, npv)?;
    call_less_put(&desk, &ndo, npv)?;
    pinned_after_fixing(&desk)
}
