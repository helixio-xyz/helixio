//! A convertible bond at the 2 November 2026 close: a bond and a call on the
//! share — the Rust twin of `examples/python/bonds/convertible_bond.py`, step
//! for step on the same verbs.
//!
//! What it is: a convertible bond pays fixed coupons like any bond, and at
//! maturity lets the holder take a fixed number of shares instead of the
//! principal. The holder converts when the shares are worth more than the
//! face, so the note is a bond with a call option on the share attached.
//! Companies issue it to borrow at a lower coupon; investors buy it for equity
//! upside with a bond's floor.
//!
//! Convention: USD-CONVERTIBLE pays semiannual coupons on 30/360, valued per
//! 100 of face. The conversion ratio is the number of shares per 100 of face,
//! so the conversion price, the share price at which converting breaks even,
//! is 100 divided by the ratio. Conversion is at maturity only and the coupons
//! are kept either way. The value is the bond's flows discounted on the SOFR
//! curve plus a European call, struck at the conversion price, on ratio x
//! face / 100 shares, priced by Black-Scholes on the share's forward.
//!
//! What it shows:
//!   1. one statement from the USD close, the share's spot and its vol grid to
//!      a market;
//!   2. a five-year convertible, its dates and its conversion price;
//!   3. bond floor plus conversion option: the two parts add up to the note,
//!      which is worth more than the floor and more than converting today;
//!   4. the conversion ratio: more shares per 100 of face are worth more;
//!   5. the share price: the note rises with the share, sits on the bond floor
//!      when the share is far below the conversion price and follows the
//!      shares when it is far above.
//!
//!   6. Early conversion, an issuer call, a holder put and a 120 bp credit spread.
//!   7. Check price and CS01 across grids with a term structure of spreads.
//!
//! Steps 1–5 use maturity conversion and risk-free discounting. Step 6
//! uses a constant maturity yield and a credit spread weighted by cash
//! redemption probability. The underlying pays no dividends.
//!
//! Market: `USD_SOFR_CLOSE` (made-up par closes) from the shared market in
//! `src/lib.rs`. The share NWND (Northwind, a fictional company), its spot and
//! its vol grid are made-up data for illustration, not a market record; so are
//! the note's terms.
//!
//! Run:  cargo run -p helixio-examples --example bonds-convertible_bond

use helixio_examples::{MARKET_DATE, USD_SOFR_CLOSE, quote_sheet};
use helixrs::Result;
use helixrs::{
    AnyInstrument, Currency, DayCountFraction, EquityOption, FixedRateBond, Frequency,
    FutureOptionVolSurface, MarketContext, OptionKind, VolConvention, template,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: NWND's spot, and its
// lognormal vol grid at three expiries by strike.
const SPOT: f64 = 84.50;
const EXPIRIES: [Date; 3] = [date(2027, 11, 19), date(2029, 11, 16), date(2031, 11, 21)];
const STRIKES: [f64; 3] = [80.0, 100.0, 120.0];
const VOLS: [[f64; 3]; 3] = [
    [0.300, 0.270, 0.250],
    [0.290, 0.265, 0.250],
    [0.280, 0.260, 0.250],
];
// Made-up terms: a five-year 2.00% note issued on 15 May 2026, each 100 of
// face convertible into one share, so the conversion price is 100.
const ISSUE: Date = date(2026, 5, 15);
const MATURITY: Date = date(2031, 5, 15);
const COUPON: f64 = 0.02;
const RATIO: f64 = 1.0;

/// The USD close with NWND's spot and vol grid pinned beside it.
fn marked(spot: f64) -> Result<MarketContext> {
    let surface = FutureOptionVolSurface::new(
        MARKET_DATE,
        EXPIRIES.to_vec(),
        STRIKES.to_vec(),
        &VOLS.iter().map(|row| row.to_vec()).collect::<Vec<_>>(),
        VolConvention::Lognormal,
    )?;
    Ok(MarketContext::new(MARKET_DATE)
        .with_recipe_quotes(Currency::USD, &quote_sheet(&[USD_SOFR_CLOSE])?)?
        .with_equity_spot("NWND", spot)?
        .with_equity_vols("NWND", surface))
}

/// The 2.00% note convertible into `ratio` NWND shares per 100 of face.
fn convertible(ratio: f64) -> Result<AnyInstrument> {
    let note = template("USD-CONVERTIBLE")?
        .convertible_bond(ISSUE, MATURITY, COUPON, 100.0, "NWND", ratio)?;
    Ok(AnyInstrument::from(note))
}

// --- 1. Mark the market --------------------------------------------------------
// A convertible reads three things: the dollar curve for its coupons and
// principal, and the share's spot and vol surface for the right to convert.
// Spot and vols are pinned under the share's name.
fn mark_the_market() -> Result<MarketContext> {
    let market = marked(SPOT)?;
    println!(
        "NWND spot {:?}; holds {:?}",
        market.equity_spot("NWND"),
        market.contents()
    );
    assert_eq!(market.equity_spot("NWND"), Some(SPOT));
    Ok(market)
}

// --- 2. Book the convertible ---------------------------------------------------
// The template supplies the semiannual 30/360 coupon schedule; the trade names
// the share and the ratio. At one share per 100 of face the holder converts
// only if NWND ends above 100, some 18% above today's 84.50.
fn book(market: &MarketContext) -> Result<(AnyInstrument, f64)> {
    let note = convertible(RATIO)?;
    let dates = note.contract_dates();
    let value = note.npv(market)?;
    println!(
        "issue {}  maturity {}  conversion price {:.2}",
        dates[0].1,
        dates[1].1,
        100.0 / RATIO
    );
    println!("convertible at ratio {RATIO:.2}: {value:.6}");
    assert_eq!((dates[0].1, dates[1].1), (ISSUE, MATURITY));
    Ok((note, value))
}

// --- 3. Bond floor plus conversion option --------------------------------------
// Never converting leaves the plain bond: the bond floor. The right to swap
// 100 of face for one share at maturity is a call on the share struck at 100.
// The two parts add up to the note exactly. The note is worth more than the
// floor (the option cannot be worth less than nothing) and more than the
// shares it converts into today (parity), since it also pays coupons.
fn floor_plus_option(market: &MarketContext, value: f64) -> Result<f64> {
    let usd = Currency::new("USD")?;
    let bond = FixedRateBond::bullet(
        usd,
        ISSUE,
        MATURITY,
        COUPON,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.0,
    )?;
    let call = EquityOption::new(
        "NWND",
        usd,
        OptionKind::Call,
        100.0 / RATIO,
        MATURITY,
        RATIO,
    )?;
    let floor = bond.instrument().npv(market)?;
    let option = AnyInstrument::from(call).npv(market)?;
    let parity = RATIO * SPOT;
    println!(
        "bond floor {floor:.6} + conversion option {option:.6} = {:.6}",
        floor + option
    );
    println!(
        "parity {parity:.2}; premium over parity {:.6}",
        value - parity
    );
    assert!(
        (floor + option - value).abs() < 1e-9,
        "bond floor + call = convertible"
    );
    assert!(value > floor && value > parity);
    Ok(floor)
}

// --- 4. The conversion ratio ---------------------------------------------------
// More shares per 100 of face means a lower conversion price and more shares
// on conversion, so the note is worth more. At 0.8 shares the conversion price
// is 125; at 1.25 shares it is 80, below today's spot.
fn conversion_ratio(market: &MarketContext, value: f64) -> Result<()> {
    let ratios = [0.8, 1.0, 1.25];
    let by_ratio = ratios
        .iter()
        .map(|&ratio| Ok(convertible(ratio)?.npv(market)?))
        .collect::<Result<Vec<f64>>>()?;
    for (ratio, worth) in ratios.iter().zip(&by_ratio) {
        println!(
            "  ratio {ratio:.2} (conversion price {:.2}): {worth:.6}",
            100.0 / ratio
        );
    }
    assert!(
        by_ratio.windows(2).all(|w| w[0] < w[1]),
        "value rises with the ratio"
    );
    assert_eq!(by_ratio[1], value);
    Ok(())
}

// --- 5. The share price --------------------------------------------------------
// Move the share and mark again. The note rises with it. Far below the
// conversion price the option is worth almost nothing and the note sits on its
// bond floor, which does not move with the share. Far above, the holder is
// sure to convert, and the note is the shares plus what the bond's coupons and
// principal are worth beyond the strike paid for them: the premium over parity
// shrinks to that.
fn share_price(note: &AnyInstrument, floor: f64) -> Result<()> {
    let spots = [20.0, 60.0, SPOT, 120.0, 400.0];
    let by_spot = spots
        .iter()
        .map(|&spot| Ok(note.npv(&marked(spot)?)?))
        .collect::<Result<Vec<f64>>>()?;
    let premiums: Vec<f64> = spots
        .iter()
        .zip(&by_spot)
        .map(|(spot, worth)| worth - RATIO * spot)
        .collect();
    for ((spot, worth), premium) in spots.iter().zip(&by_spot).zip(&premiums) {
        println!("  spot {spot:6.2}: note {worth:.6}  premium over parity {premium:.6}");
    }
    assert!(
        by_spot.windows(2).all(|w| w[0] < w[1]),
        "value rises with the share"
    );
    assert!(
        by_spot[0] - floor < 0.05,
        "far out of the money the note is its bond floor"
    );
    assert!(
        premiums.windows(2).all(|w| w[0] > w[1]),
        "the premium over parity shrinks"
    );
    assert!(premiums.iter().all(|&premium| premium > 0.0));
    Ok(())
}

fn main() -> Result<()> {
    let market = mark_the_market()?;
    let (note, value) = book(&market)?;
    let floor = floor_plus_option(&market, value)?;
    conversion_ratio(&market, value)?;
    share_price(&note, floor)?;

    // --- 6. Early conversion with a credit spread ---
    let bond = FixedRateBond::bullet(
        Currency::new("USD")?,
        ISSUE,
        MATURITY,
        COUPON,
        Frequency::SemiAnnual,
        DayCountFraction::Thirty360,
        100.,
    )?;
    let mut rights = vec![
        helixrs::ConvertibleRight {
            date: date(2029, 5, 15),
            price: 105.,
            call: true,
        },
        helixrs::ConvertibleRight {
            date: date(2028, 5, 15),
            price: 98.,
            call: false,
        },
    ];
    let tree: helixrs::LatticeConvertible = helixrs::ConvertibleBond::new(
        bond.clone(),
        "NWND",
        RATIO,
    )?
    .lattice(MARKET_DATE, 0.012, 0., 256, rights.clone())?;
    let lattice = AnyInstrument::from(tree.clone());
    println!("callable convertible {:.6}", lattice.npv(&market)?);

    // --- 7. Reprice the credit curve across grids ---
    let curve = helixrs::Curve::flat(MARKET_DATE, 0.035, helixrs::DayCountFraction::Act365Fixed)?;
    let study = tree.convertible_risk(
        &curve.view(),
        SPOT,
        0.25,
        &[(2., 0.01), (6., 0.015)],
        105.,
        0.,
        &[128, 256, 512],
        0.01,
    )?;
    for i in 0..3 {
        println!(
            "steps {:.0} price {:.6} CS01 {:.6}",
            study["steps"].numbers().unwrap()[i],
            study["price"].numbers().unwrap()[i],
            study["cs01"].numbers().unwrap()[i]
        );
    }
    // --- 8. Book multiple calls and a stepped spread schedule ---
    rights.push(helixrs::ConvertibleRight {
        date: date(2030, 5, 15),
        price: 102.,
        call: true,
    });
    let combo = helixrs::ConvertibleBond::new(bond, "NWND", RATIO)?
        .lattice(MARKET_DATE, 0., 0.023, 256, rights)?
        .with_convertible_terms(vec![(1.35, 0.009), (5., 0.019)], 95., 0.65)?;
    let combined = AnyInstrument::from(combo);
    println!("combined convertible {:.6}", combined.npv(&market)?);
    Ok(())
}
