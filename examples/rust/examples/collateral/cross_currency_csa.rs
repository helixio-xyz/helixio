//! A cross-currency swap under a USD and a EUR CSA, in four steps — the Rust
//! twin of `examples/python/collateral/cross_currency_csa.py`, step for step
//! on the same verbs.
//!
//! What it is: the collateral a cross-currency swap posts decides which curve
//! discounts each of its legs. A TRY/USD swap under a USD CSA reads
//! TRY-under-USD and USD; under a EUR CSA it reads TRY-under-EUR and
//! USD-under-EUR, two curves the market does not quote and derives instead.
//!
//! Convention: a discount key is `{currency}` for the currency's own
//! collateral and `{currency}-CSA-{collateral}` otherwise. An FX quote settles
//! on its pair's spot date, so the rate pinned is today's rate carried to spot
//! through the two curves. A cross-currency basis is quoted as a spread on the
//! EUR leg of a mark-to-market resetting EUR/USD swap.
//!
//! What it shows:
//! 1. flat curves in each currency and an FX quote that settles on spot, read
//!    back at today's rate;
//! 2. EUR-under-USD calibrated from a basis ladder, each calibration instrument repricing at its
//!    quote, the basis showing as about the same gap in zero rates;
//! 3. USD-under-EUR, the collateral switch itself, and TRY-under-EUR, which the
//!    market composes through USD as its hub;
//! 4. the one swap priced under each CSA: struck at par under USD, what the EUR
//!    CSA is worth is the whole of its NPV.
//!
//! Market: `MARKET_DATE` and the EUR/USD spot from `FX_SPOTS` (made-up) in the
//! shared market in `src/lib.rs`. The flat zero rates, the USDTRY rate and the
//! -20bp basis are made up for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example collateral-cross_currency_csa

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{FX_SPOTS, MARKET_DATE};
use helixrs::statics::templates::xccy::{CsaSpec, XccySwapTemplate};
use helixrs::{
    AnyInstrument, AnyTemplate, CalibrationInstrument, CollateralSpec, CrossCurrencySwap, Currency,
    CurrencyPair, Curve, FxRates, MarketContext, PiecewiseDiscount, Upstream, YieldCurve,
    calibrate_cross_currency_on, template,
};

// Made-up data for illustration, not a market record.
const ZERO_USD: f64 = 0.0375;
const ZERO_EUR: f64 = 0.0245;
const ZERO_TRY: f64 = 0.28; // TRY is quoted under USD collateral
const BASIS: f64 = -0.0020; // EUR/USD par basis on the EUR leg, 1Y..10Y
const USDTRY: f64 = 42.15; // today's rate
const TRY_NOTIONAL: f64 = 10_000_000.0;

fn valuation() -> Date {
    MARKET_DATE
}

fn eurusd() -> f64 {
    FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .map(|(_, _, rate)| *rate)
        .expect("the market quotes EUR/USD")
}

fn pillars() -> Vec<Date> {
    (0..11).map(|n| date(2027 + n, 11, 2)).collect()
}

fn years(d: Date) -> f64 {
    f64::from((d - valuation()).get_days()) / 365.0
}

fn pinned(df: impl Fn(Date) -> f64) -> Result<Arc<Curve>> {
    let points: Vec<(Date, f64)> = pillars().into_iter().map(|d| (d, df(d))).collect();
    Ok(Arc::new(Curve::Piecewise(
        PiecewiseDiscount::from_discount_factors(valuation(), &points)?,
    )))
}

fn flat(zero: f64) -> Result<Arc<Curve>> {
    pinned(|d| (-zero * years(d)).exp())
}

fn df(curve: &Curve, d: Date) -> f64 {
    curve
        .view::<f64>()
        .discount(d)
        .expect("a date on the curve")
}

fn xccy(code: &str) -> Result<XccySwapTemplate> {
    match template(code)? {
        AnyTemplate::Xccy(t) => Ok(t),
        _ => panic!("{code} is not a cross-currency template"),
    }
}

fn main() -> Result<()> {
    // USD/TRY settles one day after trade.
    let (start, end) = (date(2026, 11, 3), date(2031, 11, 3));
    let (usd, eur, try_u) = (flat(ZERO_USD)?, flat(ZERO_EUR)?, flat(ZERO_TRY)?);
    let try_usd = CurrencyPair::new(Currency::TRY, Currency::USD);

    // --- 1. Flat curves and a quote that settles on spot ------------------------------
    // A quote is pinned at the pair's spot date. The desk states today's USDTRY,
    // so the quote carried to spot through the two curves is what it pins, and
    // the market reads today's rate back. The USD notional is the TRY notional
    // at the forward to the start date, so the initial exchange is fair.
    let settle = MarketContext::new(valuation())
        .with_fx_rates(FxRates::from_quotes(&[(try_usd, 1.0 / USDTRY)])?)
        .fx_settlement(try_usd)
        .expect("the pair is quoted");
    let quote = (1.0 / USDTRY) * df(&try_u, settle) / df(&usd, settle);
    let market = MarketContext::new(valuation())
        .with_discount(Currency::USD, Arc::clone(&usd))
        .with_discount(Currency::EUR, Arc::clone(&eur))
        .with_discount(
            CollateralSpec::under_csa(Currency::TRY, Currency::USD),
            Arc::clone(&try_u),
        )
        .with_projection("USD-SOFR", Arc::clone(&usd))
        .with_projection("EUR-ESTR", Arc::clone(&eur))
        .with_fx_rates(FxRates::from_quotes(&[
            (CurrencyPair::new(Currency::EUR, Currency::USD), eurusd()),
            (try_usd, quote),
        ])?);
    let today = market.fx_rate_today(try_usd, Currency::USD, Currency::USD)?;
    assert!(
        (today * USDTRY - 1.0).abs() < 1e-12,
        "the quote converts today at the stated rate"
    );
    let forward = USDTRY * df(&usd, start) / df(&try_u, start);
    let usd_notional = TRY_NOTIONAL / forward;
    println!(
        "USDTRY today {USDTRY}, settles {settle} at {:.6}, forward to {start} {forward:.6}",
        1.0 / quote
    );

    // --- 2. EUR under USD from the basis ladder ---------------------------------------
    // One MtM-resetting basis swap per year at the quoted spread; the solved curve
    // reprices each at its quote, and a -20bp basis on the EUR leg is a EUR zero
    // about 20bp below the EUR curve's own.
    let basis = xccy("EUR-USD-ESTR-SOFR-BASIS")?;
    let calibration_instruments: Vec<CalibrationInstrument> = (1..=10)
        .map(|n| {
            let swap = CrossCurrencySwap::from_template(
                &basis,
                date(2026, 11, 4),
                date(2026 + n, 11, 4),
                1e7,
                eurusd(),
                BASIS,
            )?;
            let calibration_instrument = AnyInstrument::from(swap);
            let pillar = calibration_instrument
                .final_payment_date()
                .expect("two legs pay");
            Ok(CalibrationInstrument::spread(
                pillar,
                calibration_instrument,
                BASIS,
            ))
        })
        .collect::<Result<_>>()?;
    let solved = calibrate_cross_currency_on(
        &helixrs::MarketContext::new(valuation()).with_fx_rates(market.fx().clone()),
        &calibration_instruments,
        usd.as_ref(),
        usd.as_ref(),
        Some(Upstream::from(eur.as_ref())),
        &helixrs::CalibrationOptions::default(),
    )?;
    let market = market.with_discount(
        CollateralSpec::under_csa(Currency::EUR, Currency::USD),
        solved,
    );
    let (eur_u, _) = market
        .curve(&"discount(EUR-CSA-USD)".parse()?)
        .expect("the market holds the solved curve");
    for calibration_instrument in &calibration_instruments {
        assert!(
            (calibration_instrument.instrument.par_spread(&market)? - BASIS).abs() < 1e-10,
            "each calibration instrument reprices at its quote"
        );
    }
    for d in &pillars()[..10] {
        let zero_gap = (df(&eur_u, *d) / df(&eur, *d)).ln() / years(*d);
        assert!((zero_gap + BASIS).abs() < 0.0001, "about 20bp of zero");
    }
    let five = pillars()[4];
    println!(
        "EUR under USD: 5Y zero {:.4}% vs EUR {:.2}%",
        -df(&eur_u, five).ln() / years(five) * 100.0,
        ZERO_EUR * 100.0
    );

    let market = derived_under_eur(market, &usd, &eur, &eur_u, &try_u)?;
    priced_under_each_csa(&market, start, end, usd_notional)
}

fn derived_under_eur(
    market: MarketContext,
    usd: &Curve,
    eur: &Curve,
    eur_u: &Curve,
    try_u: &Curve,
) -> Result<MarketContext> {
    // --- 3. USD and TRY under EUR, through the collateral switch ----------------------
    // USD under EUR is EUR's own curve times USD's over EUR-under-USD: the one
    // curve that makes EUR/USD worth the same under either CSA. It is the switch
    // itself, so it is pinned by hand. TRY under EUR goes through USD as its hub,
    // and the market composes it from the three keys it already holds, so it
    // reads the same as the ratio written out.
    let usd_e = pinned(|d| df(eur, d) * df(usd, d) / df(eur_u, d))?;
    let market = market
        .with_discount(
            CollateralSpec::under_csa(Currency::USD, Currency::EUR),
            Arc::clone(&usd_e),
        )
        .with_discount_via(Currency::TRY, Currency::USD, Currency::EUR)?;
    println!(
        "\n{:<12} {:>12} {:>12} {:>12} {:>12}",
        "date", "EUR|USD", "USD|EUR", "TRY|USD", "TRY|EUR"
    );
    for d in &pillars()[..5] {
        let try_e = market.discount_factor(Currency::TRY, Currency::EUR, *d)?;
        let by_hand = df(try_u, *d) * df(&usd_e, *d) / df(usd, *d);
        assert!(
            (try_e - by_hand).abs() < 1e-12,
            "the composed curve is the ratio"
        );
        assert!(
            df(eur_u, *d) > df(eur, *d) && df(&usd_e, *d) < df(usd, *d),
            "the basis moves the two sides apart"
        );
        println!(
            "{d} {:>12.8} {:>12.8} {:>12.8} {try_e:>12.8}",
            df(eur_u, *d),
            df(&usd_e, *d),
            df(try_u, *d)
        );
    }
    Ok(market)
}

fn priced_under_each_csa(
    market: &MarketContext,
    start: Date,
    end: Date,
    usd_notional: f64,
) -> Result<()> {
    // --- 4. The swap under each CSA ----------------------------------------------------
    // The template under a CSA named by its currency; the swap is struck at par
    // under the USD CSA, so what the EUR CSA is worth is the whole of its NPV, in
    // TRY, the quoted leg's currency. Receiving the TRY coupon, a lower par under
    // EUR is a positive value and the other way round.
    let ccs = xccy("TRY-USD-CCS")?;
    let fx_rate = usd_notional / TRY_NOTIONAL;
    let under = |csa: &str, coupon: f64| -> Result<AnyInstrument> {
        let t = ccs.clone().with_csa(CsaSpec::named(csa)?);
        let swap = CrossCurrencySwap::from_template(&t, start, end, TRY_NOTIONAL, fx_rate, coupon)?;
        Ok(AnyInstrument::from(swap))
    };
    let coupon = under("USD", 0.0)?.par_rate(market)?;
    let mut npv = [0.0; 2];
    let mut par = [0.0; 2];
    for (i, csa) in ["USD", "EUR"].into_iter().enumerate() {
        let swap = under(csa, coupon)?;
        (npv[i], par[i]) = (swap.npv(market)?, swap.par_rate(market)?);
        println!(
            "\n{csa} CSA: npv {:>16.2} TRY, par {:.4}%",
            npv[i],
            par[i] * 100.0
        );
    }
    assert!(
        npv[0].abs() < 1e-6 * TRY_NOTIONAL,
        "struck at par under the USD CSA"
    );
    assert!(par[1] != par[0] && npv[1] != 0.0, "the CSA moves the price");
    assert_eq!(
        npv[1] > 0.0,
        par[1] < par[0],
        "a lower par is worth more to the coupon's receiver"
    );
    println!(
        "moving the CSA to EUR: {:.2} TRY, {:.4}bp of par",
        npv[1] - npv[0],
        (par[1] - par[0]) * 1e4
    );
    Ok(())
}
