//! A market built from recipes: discount curves, an FX spot, FX swaps and the
//! cross-currency basis, in five steps — the Rust twin of
//! `examples/python/curves/fx_and_basis_recipes.py`, step for step on the same
//! verbs.
//!
//! What it is: a `MarketContext` builds its curves from recipes. A recipe is
//! keyed by collateral and says, segment by segment, which quoted instruments
//! solve which curve. "USD" and "EUR" are each currency's cash under its own
//! collateral, discounted on its overnight curve. No market quotes a curve for
//! one currency's cash under the other's collateral, so the EUR/USD collateral
//! market is implied: one curve, EUR under USD, solved from EUR/USD FX swaps at
//! the short end and the €STR/SOFR cross-currency basis beyond. USD under EUR
//! is read off that curve through the collateral switch, D(USD under EUR) =
//! D(EUR) · D(USD) / D(EUR under USD), so the two directions agree on every FX
//! forward.
//!
//! Convention: an FX quote is `(base, quote, rate)`, `rate` units of `quote`
//! per `base`, and settles on the pair's spot date (two business days for
//! EUR/USD), so the rate for today is the spot carried back through the two
//! curves. An FX swap is quoted as its far outright, in USD per EUR. A basis
//! spread is paid on the EUR leg of a mark-to-market resetting €STR/SOFR swap.
//! A negative basis puts the FX swap outrights above the forward the two
//! own-collateral curves imply, EUR under USD collateral about the basis below
//! EUR's own zero rates, and USD under EUR collateral as far above USD's.
//!
//! What it shows:
//! 1. the recipes for the four keys, read from a bare market: two solved from
//!    swaps, one from FX swaps and basis, one derived;
//! 2. the two own-collateral discount curves marked from sheets, every quote
//!    repricing;
//! 3. the FX spot: its settlement date, today's rate, and the forward the two
//!    curves alone imply;
//! 4. the cross sheet, refused without a spot, then one ladder of nine
//!    pillars, every quote repricing, and USD under EUR read off it exactly at
//!    every date;
//! 5. one USD swap discounted under each collateral.
//!
//! Market: `USD_SOFR_LADDER`, `EUR_CLOSE` and `FX_SPOTS` (made-up par closes
//! and spots) from the shared market in `src/lib.rs`. The FX swap outrights and
//! the basis spreads below are made up for illustration, not a market record.
//!
//! Run:  cargo run -p helixio-examples --example curves-fx_and_basis_recipes

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::{
    EUR_CLOSE, FX_SPOTS, MARKET_DATE, Sheet, USD_SOFR_LADDER, fx_rates, quote_sheet,
};
use helixrs::calibration::CalibrationInstrument;
use helixrs::{
    AnyInstrument, CollateralSpec, Currency, CurrencyPair, Curve, MarketContext, Termination,
    YieldCurve, template,
};

// Made-up data for illustration, not a market record: EUR/USD FX swaps as far
// outrights in USD per EUR, then €STR/SOFR basis spreads on the EUR leg.
const FX_SWAPS: Sheet = &[
    ("EUR-USD-FXSWAP", "1M", 1.14519),
    ("EUR-USD-FXSWAP", "3M", 1.14821),
    ("EUR-USD-FXSWAP", "6M", 1.15264),
    ("EUR-USD-FXSWAP", "1Y", 1.16085),
];
const BASIS: Sheet = &[
    ("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0011),
    ("EUR-USD-ESTR-SOFR-BASIS", "3Y", -0.0012),
    ("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0014),
    ("EUR-USD-ESTR-SOFR-BASIS", "10Y", -0.0013),
    ("EUR-USD-ESTR-SOFR-BASIS", "30Y", -0.0008),
];
const KEYS: [&str; 4] = ["USD", "EUR", "EUR-CSA-USD", "USD-CSA-EUR"];

fn key(text: &str) -> Result<CollateralSpec> {
    Ok(text.parse()?)
}

fn eur_usd() -> CurrencyPair {
    CurrencyPair::new(Currency::EUR, Currency::USD)
}

fn pillar(calibration_instrument: &CalibrationInstrument) -> Date {
    calibration_instrument.pillar
}
fn instrument(calibration_instrument: &CalibrationInstrument) -> &AnyInstrument {
    &calibration_instrument.instrument
}
fn quote(calibration_instrument: &CalibrationInstrument) -> f64 {
    calibration_instrument.quote
}

fn discount(curve: &Curve, on: Date) -> f64 {
    curve
        .view::<f64>()
        .discount(on)
        .expect("a date on the curve")
}

fn curve(market: &MarketContext, id: &str) -> Result<Arc<Curve>> {
    let (found, _) = market
        .curve(&id.parse()?)
        .expect("the market holds the curve");
    Ok(found)
}

/// The discount rows of `key`'s recipe, in order, as (role, template).
fn segments(market: &MarketContext, key: &str) -> Vec<(String, String)> {
    let rows = market.recipes();
    let (keys, curves, roles, templates) = (
        rows["key"].text().expect("text"),
        rows["curve"].text().expect("text"),
        rows["role"].text().expect("text"),
        rows["template"].text().expect("text"),
    );
    (0..rows.len())
        .filter(|&i| keys[i] == key && curves[i] == "discount")
        .map(|i| (roles[i].clone(), templates[i].clone()))
        .collect()
}

/// The largest value, per unit notional, of any quote's instrument on the
/// market that sheet marked: zero when every quote reprices.
fn worst_calibration_instrument(
    market: &MarketContext,
    key: &CollateralSpec,
    sheet: &[Sheet],
) -> Result<f64> {
    let mut worst: f64 = 0.0;
    for calibration_instrument in
        market.recipe_calibration_instruments(key, &quote_sheet(sheet)?)?
    {
        worst = worst.max(instrument(&calibration_instrument).npv(market)?.abs());
    }
    Ok(worst)
}

fn years(on: Date) -> f64 {
    f64::from((on - MARKET_DATE).get_days()) / 365.0
}

/// How far `currency` under `collateral` sits above `currency`'s own zero
/// rate at `on`, continuously compounded.
fn zero_gap(market: &MarketContext, currency: &str, collateral: &str, on: Date) -> Result<f64> {
    let own = market.discount_factor(
        currency.parse::<Currency>()?,
        currency.parse::<Currency>()?,
        on,
    )?;
    let under = market.discount_factor(
        currency.parse::<Currency>()?,
        collateral.parse::<Currency>()?,
        on,
    )?;
    Ok((own / under).ln() / years(on))
}

fn main() -> Result<()> {
    let base = MarketContext::new(MARKET_DATE);
    the_recipes(&base)?;
    let market = own_collateral(&base)?;
    let (market, today) = the_spot(market)?;
    let market = one_ladder(&base, &market, today)?;
    one_swap_two_curves(&market)
}

fn the_recipes(base: &MarketContext) -> Result<()> {
    // --- 1. The recipes for four keys -------------------------------------------------
    // A bare market already knows how it would build each curve. USD and EUR are
    // discount curves of their own, each also projecting its overnight index. EUR
    // under USD is discounting only, its short end FX swaps and its long end the
    // basis. USD under EUR quotes nothing: it is triangulated through USD, the
    // switch, so it is read off EUR under USD and the two own curves. A trade
    // under the other currency's collateral still projects its index off its own
    // currency's curves: the collateral changes the discounting only.
    for name in KEYS {
        let recipe = base.recipe(&key(name)?)?;
        let projects: Vec<&str> = recipe.projection_indices().collect();
        println!("{name:<12} {}  projects {projects:?}", recipe.currency());
        for (role, template) in segments(base, name) {
            println!("    {role:<12} {template}");
        }
    }
    let rows = segments(base, "EUR-CSA-USD");
    let roles: Vec<&str> = rows.iter().map(|(role, _)| role.as_str()).collect();
    let templates: Vec<&str> = rows.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(roles, ["fx_swaps", "basis"], "FX swaps, then basis");
    assert_eq!(
        templates,
        [FX_SWAPS[0].0, BASIS[0].0],
        "the sheet follows the recipe"
    );
    let peer = base.recipe(&key("EUR-CSA-USD")?)?;
    assert!(
        peer.projection_indices().next().is_none(),
        "discounting only"
    );
    let switch = base.recipe(&key("USD-CSA-EUR")?)?;
    assert_eq!(
        switch.discount_via(),
        Some("USD"),
        "USD under EUR is the switch"
    );
    assert_eq!(
        segments(base, "USD-CSA-EUR"),
        [("triangulated".to_owned(), "USD".to_owned())],
        "it quotes nothing"
    );
    let usd = base.recipe(&key("USD")?)?;
    assert!(
        usd.telescopes("SOFR"),
        "one OIS curve discounts and projects"
    );
    Ok(())
}

fn own_collateral(base: &MarketContext) -> Result<MarketContext> {
    // --- 2. The discount curves under own collateral ----------------------------------
    // Each own-collateral sheet goes through its recipe: one pillar per quote, and
    // every quote's instrument is worth nothing on the curve it solved. These two
    // curves come first because the cross sheet is solved against them.
    let market = base
        .with_recipe_quotes(&key("USD")?, &quote_sheet(&[USD_SOFR_LADDER])?)?
        .with_recipe_quotes(&key("EUR")?, &quote_sheet(&[EUR_CLOSE])?)?;
    for (name, sheet) in [("USD", USD_SOFR_LADDER), ("EUR", EUR_CLOSE)] {
        let solved = curve(&market, &format!("discount({name})"))?;
        let worst = worst_calibration_instrument(&market, &key(name)?, &[sheet])?;
        println!(
            "discount({name}): {} pillars, 5Y factor {:.8}",
            solved.parameter_count(),
            discount(&solved, date(2031, 11, 4))
        );
        assert!(worst < 1e-10, "every {name} quote reprices");
    }
    assert!(
        market.discount_factor(Currency::USD, Currency::USD, date(2031, 11, 4))?
            < market.discount_factor(Currency::EUR, Currency::EUR, date(2031, 11, 4))?,
        "USD rates are higher"
    );
    Ok(market)
}

fn the_spot(market: MarketContext) -> Result<(MarketContext, f64)> {
    // --- 3. The FX spot -----------------------------------------------------------------
    // The spot links the two currencies. It settles on the spot date, so today's
    // rate is the spot carried back two days through the two curves. The two
    // curves alone also imply a forward to any date, by covered interest parity:
    // the forward that would hold if there were no basis between them.
    let market = market.with_fx_rates(fx_rates(FX_SPOTS)?);
    let spot_date = market.fx_settlement(eur_usd()).expect("the pair is quoted");
    let today = market.fx_rate_today(eur_usd(), Currency::EUR, Currency::USD)?;
    let spot = market.fx_rate(eur_usd()).expect("the pair is quoted");
    println!("\nEUR/USD {spot} settles {spot_date}; today {today:.6}");
    let quoted = FX_SPOTS
        .iter()
        .find(|(base, quote, _)| (*base, *quote) == ("EUR", "USD"))
        .map(|(_, _, rate)| *rate)
        .expect("the market quotes EUR/USD");
    assert!(spot_date > MARKET_DATE && (spot - quoted).abs() < f64::EPSILON);
    assert!(
        (today - quoted).abs() > 0.0 && (today / quoted - 1.0).abs() < 1e-3,
        "two days of carry, no more"
    );
    Ok((market, today))
}

/// USD per EUR for delivery on `on`, from the own-collateral curves alone.
fn parity_outright(market: &MarketContext, today: f64, on: Date) -> Result<f64> {
    Ok(
        today * market.discount_factor(Currency::EUR, Currency::EUR, on)?
            / market.discount_factor(Currency::USD, Currency::USD, on)?,
    )
}

fn one_ladder(base: &MarketContext, market: &MarketContext, today: f64) -> Result<MarketContext> {
    // --- 4. FX swaps and basis: one ladder ----------------------------------------------
    // The cross sheet is solved against the two own curves and the spot, so a
    // market without the spot refuses it, naming what it lacks. With the spot it
    // builds one curve, EUR under USD, one pillar per quote: FX swaps and basis
    // swaps are one ladder. The FX swaps sit above the parity outright, which is
    // the negative basis at the short end. Marking the sheet under USD-CSA-EUR
    // solves the same curve and declares USD under EUR derived from it, so the
    // switch holds exactly, inside, between and beyond the pillars.
    let mirror = key("USD-CSA-EUR")?;
    let sheet = quote_sheet(&[FX_SWAPS, BASIS])?;
    let refused = base
        .with_recipe_quotes(&key("USD")?, &quote_sheet(&[USD_SOFR_LADDER])?)?
        .with_recipe_quotes(&key("EUR")?, &quote_sheet(&[EUR_CLOSE])?)?
        .with_recipe_quotes(&mirror, &sheet)
        .expect_err("the cross sheet needs the spot")
        .to_string();
    println!(
        "\nwithout the spot: {}",
        refused.chars().take(90).collect::<String>()
    );
    let market = market.with_recipe_quotes(&mirror, &sheet)?;
    let eur_u = curve(&market, "discount(EUR-CSA-USD)")?;
    let via = market
        .discount_via(Currency::USD, Currency::EUR)
        .expect("USD under EUR is derived");
    println!(
        "EUR-CSA-USD {} pillars; USD-CSA-EUR via {}",
        eur_u.parameter_count(),
        via.code()
    );
    assert_eq!(
        eur_u.parameter_count(),
        FX_SWAPS.len() + BASIS.len(),
        "one pillar per quote, one ladder"
    );
    assert!(
        worst_calibration_instrument(&market, &mirror, &[FX_SWAPS, BASIS])? < 1e-10,
        "every FX swap and basis quote reprices"
    );
    for calibration_instrument in market
        .recipe_calibration_instruments(&mirror, &sheet)?
        .iter()
        .take(FX_SWAPS.len())
    {
        let on = pillar(calibration_instrument);
        let parity = parity_outright(&market, today, on)?;
        println!(
            "  {on}  FX swap {:.5}  parity {parity:.5}",
            quote(calibration_instrument)
        );
        assert!(
            quote(calibration_instrument) > parity,
            "the negative basis at the short end"
        );
    }
    println!(
        "\n{:<12} {:>12} {:>12} {:>13}",
        "date", "EUR|USD gap", "USD|EUR gap", "switch error"
    );
    for on in [
        date(2026, 12, 4),
        date(2027, 8, 4),
        date(2028, 11, 4),
        date(2036, 11, 4),
        date(2056, 11, 4),
    ] {
        let switch = market.discount_factor(Currency::EUR, Currency::EUR, on)?
            * market.discount_factor(Currency::USD, Currency::USD, on)?
            / discount(&eur_u, on);
        let error = market.discount_factor(Currency::USD, Currency::EUR, on)? - switch;
        let eur_gap = zero_gap(&market, "EUR", "USD", on)?;
        let usd_gap = zero_gap(&market, "USD", "EUR", on)?;
        println!(
            "{on}  {:>9.2} bp  {:>9.2} bp  {error:>13.1e}",
            eur_gap * 1e4,
            usd_gap * 1e4
        );
        assert!(error.abs() < 1e-14, "USD under EUR is the switch, exactly");
        assert!(
            eur_gap < 0.0 && usd_gap > 0.0 && (eur_gap + usd_gap).abs() < 1e-12,
            "one basis, seen from either side"
        );
    }
    for &(_, tenor, spread) in BASIS {
        let n: i16 = tenor
            .trim_end_matches('Y')
            .parse()
            .expect("a whole-year tenor");
        let gap = zero_gap(&market, "EUR", "USD", date(2026 + n, 11, 4))?;
        assert!(
            (gap - spread).abs() < 0.0005,
            "{tenor}: about the basis, in zero rate"
        );
    }
    Ok(market)
}

fn one_swap_two_curves(market: &MarketContext) -> Result<()> {
    // --- 5. One swap, two discount curves -----------------------------------------------
    // A USD swap names its discount curve through its CSA. Under its own
    // collateral it reads discount(USD); under EUR collateral it reads USD under
    // EUR, the switch just declared. Both project SOFR off the USD curve, so the
    // par rate barely moves; a receiver struck above par is worth less under EUR
    // collateral, where its coupons discount more.
    let sofr = template("USD-SOFR-OIS")?;
    let draft = sofr
        .swap(MARKET_DATE)?
        .with_maturity("10Y".parse::<Termination>()?)?
        .with_notional(50e6)
        .with_fixed_rate(0.0420);
    let own = draft.clone().with_csa(Currency::USD).build()?;
    let under_eur = draft.with_csa(Currency::EUR).build()?;
    for (csa, swap) in [("USD", &own), ("EUR", &under_eur)] {
        println!(
            "10Y receiver at 4.20% under a {csa} CSA: npv {:>14.2}, par {:.5}%",
            swap.npv(market)?,
            swap.par_rate(market)? * 100.0
        );
    }
    let (own_npv, eur_npv) = (own.npv(market)?, under_eur.npv(market)?);
    assert!(
        0.0 < eur_npv && eur_npv < own_npv,
        "more discounting, less value"
    );
    assert!(
        (own.par_rate(market)? - under_eur.par_rate(market)?).abs() < 0.0001,
        "the projection is the same"
    );
    let held: Vec<String> = market
        .contents()
        .into_iter()
        .filter(|(role, _)| *role == "discount")
        .map(|(_, key)| key)
        .collect();
    println!("\nthe market holds: {}", held.join(", "));
    Ok(())
}
