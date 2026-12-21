//! Every curve helper a recipe builds from, one recipe role at a time, in
//! seven steps — the Rust twin of `examples/python/curves/recipe_helpers.py`,
//! step for step on the same verbs.
//!
//! What it is: a recipe says how a market builds the curves under one
//! collateral key: an ordered list of discount segments, each a role and the
//! template whose quotes solve it, and for each projection index whether it
//! telescopes onto the discount curve or has a strip of its own. A quote sheet
//! is the grid: every quote on it becomes one helper (a calibration instrument), the instrument
//! struck at that quote, and the market solves each curve so every calibration instrument is
//! worth nothing on it, one pillar per quote. This example marks a market
//! through every role a recipe can hold: the eleven the shipped recipes use,
//! and the window, which a desk declares in a recipe of its own.
//!
//! Convention: a locator says where a quote sits: a tenor (`5Y`) for a
//! deposit, swap, FX swap, NDF or cross-currency swap; a meeting date for a
//! policy swap; a contract code (`DEC26`) for a future, quoted as 100 minus its
//! rate; two dates joined by `..` for a window. Rates are decimals. An FX swap
//! is an outright in USD per EUR, an NDF an outright in KRW per USD, a
//! fixed-float cross-currency swap the fixed TRY rate against SOFR flat. A
//! cross key `X-CSA-Y` is X's cash flows under collateral posted in Y.
//!
//! What it shows:
//! 1. the roles the shipped recipes build from, read from a bare market;
//! 2. one own curve from four segments (deposit, policy, futures, swaps), with
//!    SOFR projected off it by telescoping, and the quote it drops where two
//!    segments overlap;
//! 3. an index with its own strip: EURIBOR 3M solved over the €STR discount;
//! 4. FX swaps and basis solving EUR under USD, and USD under EUR derived from
//!    it through the collateral switch (triangulated);
//! 5. a fixed-float cross-currency swap solving TRY under USD with no TRY
//!    curve of its own;
//! 6. NDF outrights solving KRW under USD, and KRW under EUR triangulated
//!    through USD;
//! 7. a window the desk fixes, in a recipe its own data source supplies.
//!
//! Market: `USD_SOFR_LADDER`, `EUR_CLOSE` and `FX_SPOTS` (made-up closes and
//! spots) from the shared market in `src/lib.rs`. The USD/TRY and USD/KRW
//! spots, the TRY fixed rates, the KRW NDF outrights, the EUR/USD FX swaps and
//! basis, and the year-end window are made up for illustration, not a market
//! record.
//!
//! Run:  cargo run -p helixio-examples --example curves-recipe_helpers

use helixrs::Result;
use jiff::civil::{Date, date};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use helixio_examples::{EUR_CLOSE, FX_SPOTS, MARKET_DATE, Sheet, USD_SOFR_LADDER, quote_sheet};
use helixrs::calibration::CalibrationInstrument;
use helixrs::statics::recipes::Role;
use helixrs::{
    AnyInstrument, Book, CollateralSpec, Currency, CurrencyPair, Curve, FxRates, MarketContext,
    ProjectionSpec, RecipeAsk, RecipeSource, RecipeSpec, SourceError, Termination, WindowSpec,
    YieldCurve, template,
};

// Made-up data for illustration, not a market record.
const LOCAL_SPOTS: &[(&str, &str, f64)] = &[("USD", "TRY", 42.15), ("USD", "KRW", 1392.5)];
const CROSS: Sheet = &[
    ("EUR-USD-FXSWAP", "1M", 1.14519),
    ("EUR-USD-FXSWAP", "3M", 1.14821),
    ("EUR-USD-FXSWAP", "6M", 1.15264),
    ("EUR-USD-FXSWAP", "1Y", 1.16085),
    ("EUR-USD-ESTR-SOFR-BASIS", "2Y", -0.0011),
    ("EUR-USD-ESTR-SOFR-BASIS", "5Y", -0.0014),
    ("EUR-USD-ESTR-SOFR-BASIS", "10Y", -0.0013),
    ("EUR-USD-ESTR-SOFR-BASIS", "30Y", -0.0008),
];
const TRY_FIXED: Sheet = &[
    ("TRY-USD-CCS", "1Y", 0.33),
    ("TRY-USD-CCS", "2Y", 0.30),
    ("TRY-USD-CCS", "3Y", 0.28),
    ("TRY-USD-CCS", "5Y", 0.26),
];
const KRW_NDF: Sheet = &[
    ("KRW-USD-NDF", "1M", 1390.9),
    ("KRW-USD-NDF", "3M", 1387.6),
    ("KRW-USD-NDF", "6M", 1382.7),
    ("KRW-USD-NDF", "1Y", 1373.0),
];
const DESK_SHEET: Sheet = &[
    ("USD-SOFR-DEPO", "1W", 0.03952),
    ("USD-SOFR-MeetingOIS", "2026-12-09", 0.03816),
    ("USD-SOFR-MeetingOIS", "2026-12-31..2027-01-05", 0.0405),
    ("USD-SOFR-OIS", "2Y", 0.03745),
    ("USD-SOFR-OIS", "5Y", 0.03768),
    ("USD-SOFR-OIS", "10Y", 0.03951),
];
/// The roles the shipped recipes use. `window` is not among them: only a
/// recipe a desk states for itself fixes one.
const SHIPPED_ROLES: [&str; 11] = [
    "basis",
    "deposit",
    "fixed_float_xccy",
    "futures",
    "fx_swaps",
    "ndf",
    "own_strip",
    "policy",
    "swaps",
    "telescoping",
    "triangulated",
];

fn key(text: &str) -> Result<CollateralSpec> {
    Ok(text.parse()?)
}

fn turn() -> (Date, Date) {
    (date(2026, 12, 31), date(2027, 1, 5))
}

/// DEC26, which starts inside the window the 9 December meeting opens: added to
/// the ladder, the recipe drops it.
const DEC26: Sheet = &[("USD-SOFR-3M-FUT", "DEC26", 96.105)];

fn label(calibration_instrument: &CalibrationInstrument) -> String {
    calibration_instrument.column_label()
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

fn forward_rate(curve: &Curve, start: Date, end: Date) -> f64 {
    curve
        .view::<f64>()
        .forward_rate(start, end)
        .expect("dates on the curve")
}

fn curve(market: &MarketContext, id: &str) -> Result<Arc<Curve>> {
    let (found, _) = market
        .curve(&id.parse()?)
        .expect("the market holds the curve");
    Ok(found)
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

fn roles_of(market: &MarketContext, name: &str) -> Vec<String> {
    let rows = market.recipes();
    let (keys, roles) = (
        rows["key"].text().expect("text"),
        rows["role"].text().expect("text"),
    );
    (0..rows.len())
        .filter(|&i| keys[i] == name)
        .map(|i| roles[i].clone())
        .collect()
}

fn zero(market: &MarketContext, currency: &str, collateral: &str, on: Date) -> Result<f64> {
    let t = f64::from((on - MARKET_DATE).get_days()) / 365.0;
    Ok(-market
        .discount_factor(
            currency.parse::<Currency>()?,
            collateral.parse::<Currency>()?,
            on,
        )?
        .ln()
        / t)
}

/// A desk's data source for recipes: its own USD curve, with the year-end turn
/// fixed as a window whatever the sheet's grid.
struct DeskRecipes;

impl RecipeSource for DeskRecipes {
    fn recipes(&self, _ask: &RecipeAsk) -> std::result::Result<Vec<RecipeSpec>, SourceError> {
        let (start, end) = turn();
        let mut spec = RecipeSpec::new(CollateralSpec::from(Currency::USD), "USD");
        spec.discount = vec![
            (Role::Deposit, "USD-SOFR-DEPO".to_owned()),
            (Role::PolicyPath, "USD-SOFR-MeetingOIS".to_owned()),
            (Role::ParSwaps, "USD-SOFR-OIS".to_owned()),
        ];
        spec.projection = BTreeMap::from([("SOFR".to_owned(), ProjectionSpec::Telescoping)]);
        spec.windows = vec![WindowSpec {
            template: "USD-SOFR-MeetingOIS".to_owned(),
            start,
            end,
        }];
        Ok(vec![spec])
    }
}

fn main() -> Result<()> {
    let base = MarketContext::new(MARKET_DATE);
    the_roles(&base);
    let market = own_curve(&base)?;
    let market = own_strip(&base, &market)?;
    let market = fx_swaps_and_basis(&base, &market)?;
    let market = fixed_float(&base, &market)?;
    let market = ndf_and_triangle(&base, &market)?;
    desk_window()?;
    let held: Vec<String> = market
        .contents()
        .into_iter()
        .filter(|(role, _)| *role == "discount")
        .map(|(_, key)| key)
        .collect();
    println!("\nthe market holds: {}", held.join(", "));
    Ok(())
}

fn the_roles(base: &MarketContext) {
    // --- 1. The roles a recipe builds from ----------------------------------------------
    // A bare market lists every shipped recipe, one row per segment and one per
    // projection source. The role says what kind of helper a quote becomes: a
    // deposit, a meeting-dated policy swap, a future, a par swap, an FX swap, a
    // basis swap, a fixed-float cross-currency swap or an NDF. Two roles quote
    // nothing: a telescoping projection reads its discount curve, and a
    // triangulated key is the ratio of three others.
    let rows = base.recipes();
    let column = |name: &str| rows[name].text().expect("text");
    let (keys, curves, roles, templates) = (
        column("key"),
        column("curve"),
        column("role"),
        column("template"),
    );
    let mut first: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, role) in roles.iter().enumerate() {
        first.entry(role.as_str()).or_insert(i);
    }
    for (role, &i) in &first {
        let shown = if templates[i].is_empty() {
            "(derived)"
        } else {
            templates[i].as_str()
        };
        println!("{role:<17} e.g. {:<12} {:<20} {shown}", keys[i], curves[i]);
    }
    let seen: BTreeSet<&str> = first.keys().copied().collect();
    assert_eq!(
        seen,
        SHIPPED_ROLES.into_iter().collect(),
        "the shipped roles"
    );
}

fn own_curve(base: &MarketContext) -> Result<MarketContext> {
    // --- 2. One own curve from four segments --------------------------------------------
    // The USD recipe reads its sheet short end first: an overnight deposit, the
    // 9 December policy meeting, three SOFR futures, then par OIS swaps. Each
    // quote becomes one calibration instrument whose pillar is the date it fixes, so the curve has
    // one pillar per quote and every calibration instrument reprices. SOFR telescopes: one OIS
    // curve both discounts and projects, so the projection is the discount curve.
    //
    // The segments' order is also their precedence. Quote DEC26 as well and it
    // starts on 16 December, inside the window the 9 December meeting opens,
    // which runs to 28 January: the two would price the same weeks, so the
    // recipe keeps the meeting, drops the future and reports it beside the curve.
    let usd_key = key("USD")?;
    let sheet = quote_sheet(&[USD_SOFR_LADDER])?;
    let market = base.with_recipe_quotes(&usd_key, &sheet)?;
    let calibration_instruments = base.recipe_calibration_instruments(&usd_key, &sheet)?;
    for calibration_instrument in &calibration_instruments {
        println!(
            "  {:<16} {:>9.5} -> pillar {}",
            label(calibration_instrument),
            calibration_instrument.quote,
            pillar(calibration_instrument)
        );
    }
    let usd = curve(&market, "discount(USD)")?;
    assert_eq!(
        usd.parameter_count(),
        calibration_instruments.len(),
        "one pillar per quote"
    );
    assert_eq!(calibration_instruments.len(), USD_SOFR_LADDER.len());
    assert!(
        market.dropped_quotes().is_empty(),
        "the ladder's segments meet cleanly"
    );
    let overlapping = quote_sheet(&[DEC26, USD_SOFR_LADDER])?;
    let dropped = base
        .with_recipe_quotes(&usd_key, &overlapping)?
        .dropped_quotes();
    // The columns Python's table shows: the quote and what it overlaps.
    for (curve_id, quote) in &dropped {
        println!(
            "  {curve_id}: {} {} at {:.6} dropped, overlapped by {} from {}",
            quote.template, quote.locator, quote.value, quote.overlapped_by, quote.handover
        );
    }
    let locators: Vec<String> = dropped.iter().map(|(_, q)| q.locator.to_string()).collect();
    assert_eq!(locators, ["DEC26"], "DEC26 overlaps the December meeting");
    assert!(
        worst_calibration_instrument(&market, &usd_key, &[USD_SOFR_LADDER])? < 1e-10,
        "every quote reprices"
    );
    let recipe = base.recipe(&usd_key)?;
    assert!(recipe.telescopes("SOFR"), "SOFR telescopes");
    let sofr = curve(&market, "projection(USD-SOFR)")?;
    assert!(
        (discount(&sofr, date(2030, 1, 4)) - discount(&usd, date(2030, 1, 4))).abs() < f64::EPSILON
    );
    Ok(market)
}

fn own_strip(base: &MarketContext, market: &MarketContext) -> Result<MarketContext> {
    // --- 3. An index with its own strip -------------------------------------------------
    // EUR discounts on €STR, which telescopes, while EURIBOR 3M carries credit and
    // term premium over the overnight rate, so it has a strip of its own: par
    // EURIBOR swaps solved for the EURIBOR forward curve over the €STR discount
    // curve already built. A forward on it sits above the €STR forward.
    let eur_key = key("EUR")?;
    let market = market.with_recipe_quotes(&eur_key, &quote_sheet(&[EUR_CLOSE])?)?;
    let eur = base.recipe(&eur_key)?;
    let projects: Vec<&str> = eur.projection_indices().collect();
    let strip = eur.own_strip("EURIBOR").expect("EURIBOR has its own strip");
    println!("\nEUR projects {projects:?}: EURIBOR on {strip}");
    let euribor = curve(&market, "projection(EUR-EURIBOR-3M)")?;
    let estr = curve(&market, "projection(EUR-ESTR)")?;
    let (start, end) = (date(2027, 11, 4), date(2028, 2, 4));
    let (e, s) = (
        forward_rate(&euribor, start, end),
        forward_rate(&estr, start, end),
    );
    println!(
        "3M forward from {start}: EURIBOR {:.4}%, €STR {:.4}%",
        e * 100.0,
        s * 100.0
    );
    assert!(strip == "EUR-EURIBOR-3M-IRS" && eur.telescopes("ESTR"));
    let quotes = EUR_CLOSE
        .iter()
        .filter(|(t, _, _)| *t == "EUR-EURIBOR-3M-IRS")
        .count();
    assert_eq!(
        euribor.parameter_count(),
        quotes,
        "one pillar per EURIBOR quote"
    );
    assert!(
        worst_calibration_instrument(&market, &eur_key, &[EUR_CLOSE])? < 1e-10,
        "every €STR and EURIBOR quote reprices"
    );
    assert!(e > s, "the term premium");
    Ok(market)
}

fn all_spots() -> Result<FxRates> {
    let quotes: Vec<(CurrencyPair, f64)> = FX_SPOTS
        .iter()
        .chain(LOCAL_SPOTS)
        .map(|&(b, q, rate)| {
            (
                CurrencyPair::new(
                    b.parse().expect("a currency"),
                    q.parse().expect("a currency"),
                ),
                rate,
            )
        })
        .collect();
    Ok(FxRates::from_quotes(&quotes)?)
}

fn fx_swaps_and_basis(base: &MarketContext, market: &MarketContext) -> Result<MarketContext> {
    // --- 4. FX swaps and basis, and the triangulated mirror -----------------------------
    // EUR under USD collateral is one curve: FX swaps at the short end, basis swaps
    // beyond, one ladder. Marked under USD-CSA-EUR, the market also declares USD
    // under EUR as the collateral switch, D(EUR) · D(USD) / D(EUR-CSA-USD), the
    // triangulated role, which quotes nothing.
    let mirror = key("USD-CSA-EUR")?;
    let market = market
        .clone()
        .with_fx_rates(all_spots()?)
        .with_recipe_quotes(&mirror, &quote_sheet(&[CROSS])?)?;
    let eur_u = curve(&market, "discount(EUR-CSA-USD)")?;
    let via = market
        .discount_via(Currency::USD, Currency::EUR)
        .expect("USD under EUR is derived");
    println!(
        "\nEUR-CSA-USD {:?}: {} pillars",
        roles_of(base, "EUR-CSA-USD"),
        eur_u.parameter_count()
    );
    println!(
        "USD-CSA-EUR {:?} via {}",
        roles_of(base, "USD-CSA-EUR"),
        via.code()
    );
    assert_eq!(
        eur_u.parameter_count(),
        CROSS.len(),
        "FX swaps and basis are one ladder"
    );
    assert!(
        worst_calibration_instrument(&market, &mirror, &[CROSS])? < 1e-10,
        "every FX swap and basis quote reprices"
    );
    let on = date(2036, 11, 4);
    let switch = market.discount_factor(Currency::EUR, Currency::EUR, on)?
        * market.discount_factor(Currency::USD, Currency::USD, on)?
        / discount(&eur_u, on);
    assert!(
        (market.discount_factor(Currency::USD, Currency::EUR, on)? - switch).abs() < 1e-14,
        "the switch, exactly"
    );
    Ok(market)
}

fn fixed_float(base: &MarketContext, market: &MarketContext) -> Result<MarketContext> {
    // --- 5. A fixed-float cross-currency swap ------------------------------------------
    // For a currency whose own rates market is thin, the market quotes the fixed
    // rate on a TRY leg against SOFR flat on a USD leg. Those calibration instruments solve TRY under
    // USD collateral straight from the USD curves and the spot, so no TRY curve of
    // its own is needed. A lira rate in the high twenties shows in the zero rate.
    let try_key = key("TRY-CSA-USD")?;
    let market = market.with_recipe_quotes(&try_key, &quote_sheet(&[TRY_FIXED])?)?;
    let try_u = curve(&market, "discount(TRY-CSA-USD)")?;
    let three = zero(&market, "TRY", "USD", date(2029, 11, 2))?;
    println!(
        "\nTRY-CSA-USD {:?}: {} pillars, 3Y zero {:.2}%",
        roles_of(base, "TRY-CSA-USD"),
        try_u.parameter_count(),
        three * 100.0
    );
    assert_eq!(
        try_u.parameter_count(),
        TRY_FIXED.len(),
        "one pillar per quote"
    );
    assert!(
        worst_calibration_instrument(&market, &try_key, &[TRY_FIXED])? < 1e-10,
        "every fixed rate reprices"
    );
    assert!(
        !market
            .contents()
            .iter()
            .any(|(role, key)| *role == "discount" && key == "TRY"),
        "no TRY own curve"
    );
    assert!(three > 0.20);
    Ok(market)
}

fn ndf_and_triangle(base: &MarketContext, market: &MarketContext) -> Result<MarketContext> {
    // --- 6. NDF outrights, and a third-currency triangle --------------------------------
    // A non-deliverable currency's offshore curve comes from its NDF outrights:
    // each settles in dollars on the fixing, so it pins KRW under USD collateral.
    // The sheet quotes KRW per USD as the market does; the calibration instrument reads its quote in
    // the template's own direction, USD per KRW. KRW under EUR collateral is not
    // quoted at all: it is triangulated through USD, D(EUR) · D(KRW-CSA-USD) /
    // D(EUR-CSA-USD), from three curves the market now holds.
    let krw_key = key("KRW-CSA-USD")?;
    let sheet = quote_sheet(&[KRW_NDF])?;
    let market = market
        .with_recipe_quotes(&krw_key, &sheet)?
        .with_discount_via(Currency::KRW, Currency::USD, Currency::EUR)?;
    let krw_u = curve(&market, "discount(KRW-CSA-USD)")?;
    println!(
        "\nKRW-CSA-USD {:?}: {} pillars",
        roles_of(base, "KRW-CSA-USD"),
        krw_u.parameter_count()
    );
    for (&(_, tenor, outright), calibration_instrument) in KRW_NDF
        .iter()
        .zip(&market.recipe_calibration_instruments(&krw_key, &sheet)?)
    {
        println!(
            "  {tenor:>3} {outright:>8} KRW per USD -> calibration instrument quote {:.8} USD per KRW",
            quote(calibration_instrument)
        );
        assert!(
            (quote(calibration_instrument) * outright - 1.0).abs() < 1e-12,
            "the same outright, turned"
        );
    }
    assert!(
        worst_calibration_instrument(&market, &krw_key, &[KRW_NDF])? < 1e-10,
        "every NDF reprices"
    );
    let on = date(2027, 5, 4);
    let eur_u = curve(&market, "discount(EUR-CSA-USD)")?;
    let triangle = market.discount_factor(Currency::EUR, Currency::EUR, on)? * discount(&krw_u, on)
        / discount(&eur_u, on);
    let via = market
        .discount_via(Currency::KRW, Currency::EUR)
        .expect("KRW under EUR is derived");
    let read = market.discount_factor(Currency::KRW, Currency::EUR, on)?;
    println!("KRW under EUR via {}: DF {read:.8} on {on}", via.code());
    assert!(
        (read - triangle).abs() < 1e-14,
        "the ratio of its three sources"
    );
    Ok(market)
}

fn desk_window() -> Result<()> {
    // --- 7. A window the desk fixes -----------------------------------------------------
    // A recipe a desk states for itself can fix a window: a policy swap over the
    // year-end turn, quoted whatever else the sheet's grid holds. The desk's data
    // source supplies the recipe for the keys a book discounts on; the window row
    // then sits in the recipe, the sheet quotes it as `start..end`, and it is one
    // more pillar, at the window's end. A log-linear curve holds one forward
    // between two pillars, so the turn's level reaches back to the deposit's
    // pillar and the forward into the turn reads as the one across it. Past it,
    // the 9 December meeting swap pins a lower rate. A step curve with a pillar at
    // the window's start, the policy path `curves/curve_helpers` builds, confines
    // the turn to its days.
    let trade = template("USD-SOFR-OIS")?
        .swap(MARKET_DATE)?
        .with_maturity("5Y".parse::<Termination>()?)?
        .with_fixed_rate(0.038)
        .build()?;
    let book = Book::new().add("USD-5Y", trade, 1.0);
    let usd_key = key("USD")?;
    let desk = MarketContext::new(MARKET_DATE).with_recipes_from(&book, &DeskRecipes)?;
    let recipe = desk.recipe(&usd_key)?;
    let window = recipe.windows().first().expect("one window");
    println!(
        "\ndesk USD {:?}: window on {} {}..{}",
        roles_of(&desk, "USD"),
        window.template,
        window.start,
        window.end
    );
    let (start, end) = turn();
    assert!(roles_of(&desk, "USD").iter().any(|r| r == "window") && window.start == start);
    let desk = desk.with_recipe_quotes(&usd_key, &quote_sheet(&[DESK_SHEET])?)?;
    let usd = curve(&desk, "discount(USD)")?;
    let into = forward_rate(&usd, date(2026, 12, 10), start);
    let across = forward_rate(&usd, start, end);
    let after = forward_rate(&usd, end, date(2027, 1, 28));
    println!(
        "{} pillars; forward into the turn {:.4}%, across it {:.4}%, after it {:.4}%",
        usd.parameter_count(),
        into * 100.0,
        across * 100.0,
        after * 100.0
    );
    assert_eq!(
        usd.parameter_count(),
        DESK_SHEET.len(),
        "the window is one more pillar"
    );
    assert!(
        worst_calibration_instrument(&desk, &usd_key, &[DESK_SHEET])? < 1e-10,
        "every quote reprices, the window's too"
    );
    assert!(
        (into - across).abs() < 1e-12,
        "one forward between two pillars"
    );
    assert!(across > after, "the turn's level ends with the window");
    Ok(())
}
