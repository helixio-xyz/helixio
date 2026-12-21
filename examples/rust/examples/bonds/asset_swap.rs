//! An asset swap at the 2 November 2026 close: a fixed bond quoted as a
//! floating spread — the Rust twin of `examples/python/bonds/asset_swap.py`,
//! step for step on the same verbs.
//!
//! What it is: an investor buys a fixed-rate bond and, in the same package,
//! enters a swap that pays away the bond's fixed coupons and receives a
//! floating index plus a spread. The package turns a fixed bond into a
//! floating-rate credit exposure, and the spread it earns (the asset-swap
//! spread) is how credit desks compare bonds of different coupons and
//! maturities on one scale. The cross-currency version swaps the same euro
//! bond into dollar floating flows, for a dollar investor who wants the euro
//! issuer's credit without the currency or rate risk.
//!
//! Convention: par-par, the investor pays par (100) for the package whatever
//! the bond's dirty price, and the swap absorbs the difference up front; the
//! floating leg runs on the face. Proceeds: the floating leg runs on the cash
//! actually paid, the dirty price. The floating leg here is three-month
//! EURIBOR, ACT/360, reset quarterly and rolled back from the bond's maturity;
//! the package settles T+2, on 4 November, so no reset has fixed yet. The
//! cross-currency package converts the face at a contract EUR/USD rate and
//! pays dollar SOFR, compounded quarterly.
//!
//! What it shows:
//!   1. the bond and the package around it;
//!   2. the par asset-swap spread, at which the package is worth nothing;
//!   3. the value is a straight line in the spread, with the annuity as slope;
//!   4. par-par against proceeds: the price ratio links their spreads;
//!   5. a EURIBOR basis over €STR lands in the spread;
//!   6. the same bond swapped into dollars, par spread and FX exposure.
//!
//! Market: `EUR_CLOSE`, `USD_SOFR_CLOSE` and `FX_SPOTS` (made-up closes),
//! `EUR_ESTR_PRINTS` and `USD_SOFR_PRINTS` (synthetic) from the shared market
//! in `src/lib.rs`. The bond, its price and the traded spread are made-up data
//! for illustration, not a market record: a fictional corporate, Examplia
//! Industrie SA. With no cross-currency basis quoted in the shared market,
//! euro cash under a dollar CSA is discounted on the €STR curve itself, a
//! simplification a real desk would replace with a basis-implied curve.
//!
//! Run:  cargo run -p helixio-examples --example bonds-asset_swap

use helixio_examples::{
    EUR_CLOSE, EUR_ESTR_PRINTS, FX_SPOTS, MARKET_DATE, USD_SOFR_CLOSE, USD_SOFR_PRINTS, fixings,
    quote_sheet,
};
use helixrs::Result;
use helixrs::{
    AnyInstrument, AssetSwap, AssetSwapKind, CallableBond, CollateralSpec, CrossCurrencyAssetSwap,
    Currency, CurrencyPair, DayCountFraction, FixedRateBond, Frequency, FxRates, MarketContext,
    Period, QuoteSheet, YieldCurve,
};
use jiff::civil::{Date, date};

// Made-up data for illustration, not a market record: Examplia Industrie SA
// 3.25% annual notes of 15 June 2031, ten million face, bought at 101.20 dirty
// for settlement on 4 November 2026; the desk's traded spread is 50bp.
const FACE: f64 = 10_000_000.0;
const COUPON: f64 = 0.0325;
const ISSUE: Date = date(2025, 6, 15);
const MATURITY: Date = date(2031, 6, 15);
const START: Date = date(2026, 11, 4);
const PRICE: f64 = 101.20;
const TRADED: f64 = 0.0050;
const EURIBOR: &str = "EUR-EURIBOR-3M";

fn eur() -> Currency {
    Currency::new("EUR").expect("a registered currency")
}

/// The bond bought at `price` dirty, swapped into `index` plus `spread`.
fn package(
    bullet: &CallableBond,
    index: &str,
    price: f64,
    spread: f64,
    kind: AssetSwapKind,
    sold: bool,
) -> Result<AssetSwap> {
    let built = AssetSwap::new(
        bullet.clone(),
        START,
        index,
        "3M".parse::<Period>()?,
        FACE,
        price,
        spread,
    )?
    .with_kind(kind);
    Ok(if sold {
        built.with_position(helixrs::Position::Short)
    } else {
        built
    })
}

/// The par-par EURIBOR package, as the instrument every reading takes.
fn euribor(
    bullet: &CallableBond,
    price: f64,
    spread: f64,
    kind: AssetSwapKind,
    sold: bool,
) -> Result<AnyInstrument> {
    Ok(AnyInstrument::from(package(
        bullet, EURIBOR, price, spread, kind, sold,
    )?))
}

/// The EUR market marked from `sheet`, with the €STR prints.
fn marked(sheet: &QuoteSheet) -> Result<MarketContext> {
    Ok(MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[EUR_ESTR_PRINTS])?)
        .with_recipe_quotes(eur(), sheet)?)
}

fn discount_at(market: &MarketContext, id: &str, day: Date) -> Result<f64> {
    let (curve, _) = market.curve(&id.parse()?).expect("the curve is marked");
    Ok(curve.view::<f64>().discount(day)?)
}

// --- 1. The bond and the package around it -------------------------------------
// The bond on its own is a plain bullet; the package is booked on the callable
// form with no calls, which is how every bond enters a structure. The first
// market is one curve: €STR discounts and also projects EURIBOR, so there is no
// basis yet and the spread is pure bond-versus-curve. On that market the "fair"
// dirty price is what the bond's flows are worth, carried to settlement.
fn the_bond() -> Result<(CallableBond, MarketContext, f64)> {
    let bond = FixedRateBond::bullet(
        eur(),
        ISSUE,
        MATURITY,
        COUPON,
        Frequency::Annual,
        DayCountFraction::ActActIcma,
        FACE,
    )?;
    let bullet = CallableBond::new(bond, Vec::new());
    let estr_rows = EUR_CLOSE
        .iter()
        .copied()
        .filter(|(template, _, _)| *template == "EUR-ESTR-OIS");
    let estr_only = marked(&QuoteSheet::from_rows(estr_rows)?)?;
    let (estr, _) = estr_only
        .curve(&"discount(EUR)".parse()?)
        .expect("the €STR curve");
    let one_curve = estr_only.clone().with_projection(EURIBOR, (*estr).clone());
    let worth = AnyInstrument::from(bullet.clone()).npv(&one_curve)?;
    let fair = worth / discount_at(&one_curve, "discount(EUR)", START)? / FACE * 100.0;
    println!("bond worth on €STR   {worth:.2}");
    println!("fair dirty price     {fair:.6}   paid {PRICE:.2}");
    assert!(
        fair > PRICE,
        "bought below its curve value: the spread will be positive"
    );
    Ok((bullet, one_curve, fair))
}

// --- 2. The par asset-swap spread ---------------------------------------------
// The par spread is the spread over EURIBOR at which the package, bought at
// 101.20, is worth nothing to the buyer. It is the bond's credit spread as the
// swap market sees it: what the investor earns over the floating index for
// taking the issuer's risk. Struck there, the package is worth zero.
fn par_spread(bullet: &CallableBond, one_curve: &MarketContext) -> Result<f64> {
    let par = euribor(bullet, PRICE, 0.0, AssetSwapKind::ParPar, false)?.par_spread(one_curve)?;
    println!("par asset-swap spread  {:.4} bp", par * 10_000.0);
    assert!(par > 0.0);
    let struck = euribor(bullet, PRICE, par, AssetSwapKind::ParPar, false)?;
    assert!(
        struck.npv(one_curve)?.abs() < 1e-6,
        "struck at par, worth nothing"
    );
    Ok(par)
}

// --- 3. The value is a straight line in the spread ----------------------------
// Every basis point of spread is paid on every floating period, so the
// package's value moves by the floating leg's annuity (notional x accrual x
// discount factor, summed) per unit of spread, and not at all otherwise: the
// second difference is zero. A package traded at 50bp is therefore worth
// (traded - par) x annuity, and the seller holds exactly the opposite.
fn linear_in_the_spread(bullet: &CallableBond, one_curve: &MarketContext, par: f64) -> Result<f64> {
    let at = |spread: f64| -> Result<f64> {
        Ok(euribor(bullet, PRICE, spread, AssetSwapKind::ParPar, false)?.npv(one_curve)?)
    };
    let (zero, one, two) = (at(0.0)?, at(0.01)?, at(0.02)?);
    let annuity = (two - zero) / 0.02;
    let marked = at(TRADED)?;
    let sold = euribor(bullet, PRICE, TRADED, AssetSwapKind::ParPar, true)?.npv(one_curve)?;
    println!("annuity              {annuity:.2}  (currency-years)");
    println!("traded at {:.0}bp, buyer  {marked:.2}", TRADED * 10_000.0);
    println!("traded at {:.0}bp, seller {sold:.2}", TRADED * 10_000.0);
    assert!(
        (zero - 2.0 * one + two).abs() < 1e-6,
        "linear in the spread"
    );
    assert!((marked - (TRADED - par) * annuity).abs() < 1e-6);
    assert_eq!(sold, -marked, "payer = -receiver");
    Ok(annuity)
}

// --- 4. Par-par against proceeds -----------------------------------------------
// Bought at exactly its fair price, either kind leaves only the floating leg's
// small residual (a projection-versus-discount timing effect), and the two
// agree. Away from fair, a proceeds package runs the floating leg on the cash
// paid, 101.20% of face, so the same up-front premium is spread over a bigger
// notional: the spread above the residual shrinks by the price ratio.
fn par_par_against_proceeds(
    bullet: &CallableBond,
    one_curve: &MarketContext,
    fair: f64,
    par: f64,
) -> Result<()> {
    let spread = |price: f64, kind: AssetSwapKind| -> Result<f64> {
        Ok(euribor(bullet, price, 0.0, kind, false)?.par_spread(one_curve)?)
    };
    let residual = spread(fair, AssetSwapKind::ParPar)?;
    let residual_proceeds = spread(fair, AssetSwapKind::Proceeds)?;
    let proceeds = spread(PRICE, AssetSwapKind::Proceeds)?;
    println!(
        "residual, each kind  {:.6} bp  {:.6} bp",
        residual * 10_000.0,
        residual_proceeds * 10_000.0
    );
    println!("par-par spread       {:.4} bp", par * 10_000.0);
    println!("proceeds spread      {:.4} bp", proceeds * 10_000.0);
    assert!(residual.abs() < 1e-5 && (residual - residual_proceeds).abs() < 1e-12);
    assert!(((proceeds - residual) - (par - residual) / (PRICE / 100.0)).abs() < 1e-12);
    assert!(
        proceeds < par,
        "a premium bond's proceeds spread is the tighter"
    );
    Ok(())
}

// --- 5. A EURIBOR basis lands in the spread ------------------------------------
// On the full EUR close EURIBOR is projected off its own curve, above €STR.
// The discount curve is the same, but the floating leg the buyer receives now
// pays more, so less spread is needed on top: the par spread falls by the
// basis, and the slope is still the annuity.
fn basis_in_the_spread(
    bullet: &CallableBond,
    one_curve: &MarketContext,
    par: f64,
    annuity: f64,
) -> Result<()> {
    let on_basis = marked(&quote_sheet(&[EUR_CLOSE])?)?;
    let at = |spread: f64| euribor(bullet, PRICE, spread, AssetSwapKind::ParPar, false);
    let par_on_basis = at(0.0)?.par_spread(&on_basis)?;
    let slope = (at(0.02)?.npv(&on_basis)? - at(0.0)?.npv(&on_basis)?) / 0.02;
    println!("par spread, one curve  {:.4} bp", par * 10_000.0);
    println!("par spread, on a basis {:.4} bp", par_on_basis * 10_000.0);
    println!(
        "basis taken out        {:.4} bp",
        (par - par_on_basis) * 10_000.0
    );
    assert_eq!(
        discount_at(&on_basis, "discount(EUR)", MATURITY)?,
        discount_at(one_curve, "discount(EUR)", MATURITY)?
    );
    assert!(par_on_basis < par);
    assert!(
        (slope - annuity).abs() < 1e-6,
        "the basis moves the level, not the annuity"
    );
    assert!(at(par_on_basis)?.npv(&on_basis)?.abs() < 1e-6);
    Ok(())
}

// --- 6. The same bond swapped into dollars ------------------------------------
// A dollar investor buys the euro bond and swaps it into SOFR: the package
// converts the face at a contract EUR/USD rate (here the close's spot) and the
// floating leg pays compounded SOFR plus a spread in dollars. The bond's euro
// flows are valued on their own curve under the dollar CSA and converted at
// spot, so the package is struck at a par spread that zeroes it, the seller
// holds the opposite, and the buyer stays short the bond's euro value in FX: a
// cent up in spot costs about a cent of the bond's euro value.
fn into_dollars(bullet: &CallableBond) -> Result<()> {
    let (_, _, eur_usd) = *FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .expect("EUR/USD at the close");
    let usd = Currency::new("USD")?;
    let marked_usd = MarketContext::new(MARKET_DATE)
        .with_fixings(fixings(&[EUR_ESTR_PRINTS, USD_SOFR_PRINTS])?)
        .with_recipe_quotes(eur(), &quote_sheet(&[EUR_CLOSE])?)?
        .with_recipe_quotes(usd, &quote_sheet(&[USD_SOFR_CLOSE])?)?;
    let (estr, _) = marked_usd
        .curve(&"discount(EUR)".parse()?)
        .expect("the €STR curve");
    let dollars = |spot: f64| -> Result<MarketContext> {
        Ok(marked_usd
            .clone()
            .with_discount(CollateralSpec::under_csa(eur(), usd), estr.clone())
            .with_fx_rates(FxRates::from_quotes(&[(
                CurrencyPair::new(eur(), usd),
                spot,
            )])?))
    };
    let cross = |spread: f64, sold: bool| -> Result<AnyInstrument> {
        let leg = package(
            bullet,
            "USD-SOFR",
            PRICE,
            spread,
            AssetSwapKind::ParPar,
            sold,
        )?;
        Ok(AnyInstrument::from(CrossCurrencyAssetSwap::new(
            leg, usd, eur_usd,
        )?))
    };
    let on_spot = dollars(eur_usd)?;
    let par_usd = cross(0.0, false)?.par_spread(&on_spot)?;
    let moved =
        cross(0.0, false)?.npv(&dollars(eur_usd + 0.01)?)? - cross(0.0, false)?.npv(&on_spot)?;
    let bond_eur = AnyInstrument::from(bullet.clone()).npv(&marked_usd)?;
    let buyer = cross(TRADED, false)?.npv(&on_spot)?;
    println!("SOFR par spread      {:.4} bp", par_usd * 10_000.0);
    println!("traded 50bp, buyer   {buyer:.2} USD");
    println!("spot +1 cent         {moved:.2} USD against -0.01 x {bond_eur:.2}");
    assert!(
        cross(par_usd, false)?.npv(&on_spot)?.abs() < 1e-6,
        "struck at par, worth nothing"
    );
    assert_eq!(cross(TRADED, true)?.npv(&on_spot)?, -buyer);
    assert!(
        (moved + 0.01 * bond_eur).abs() < 1e-3 * (0.01 * bond_eur).abs(),
        "short the bond's euro value in FX"
    );
    Ok(())
}

fn main() -> Result<()> {
    let (bullet, one_curve, fair) = the_bond()?;
    let par = par_spread(&bullet, &one_curve)?;
    let annuity = linear_in_the_spread(&bullet, &one_curve, par)?;
    par_par_against_proceeds(&bullet, &one_curve, fair, par)?;
    basis_in_the_spread(&bullet, &one_curve, par, annuity)?;
    into_dollars(&bullet)
}
