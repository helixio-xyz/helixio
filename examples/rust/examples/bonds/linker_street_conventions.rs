//! Street quoting conventions for inflation-linked bonds, UK, Australia and
//! Brazil, in 5 steps — the Rust twin of
//! `examples/python/bonds/linker_street_conventions.py`, step for step on the
//! same verbs.
//!
//! What it is: every linker market pays a real coupon on indexed principal,
//! but each one turns a real yield into a settlement price by its own
//! published rule. A UK index-linked gilt quotes a money price, an Australian
//! capital-indexed bond a price per 100 face that carries the indexation
//! factor Kt, and a Brazilian NTN-B a unit price (PU) in reais: a quotation
//! times the updated nominal value (VNA). These are quote conventions, not
//! valuations: no discount curve enters any of them.
//!
//! Convention: UK (DMO): old gilts read RPI eight months back, flat within the
//! month, and price with an assumed 3% future inflation, so the screen shows a
//! money yield; new gilts read three months back, interpolated daily, and
//! settle at the real price times the index ratio. Yields compound
//! semiannually. Australia (AOFM): quarterly coupons, quarterly compounding,
//! the index two quarters back; the price is rounded to three decimals. Brazil
//! (ANBIMA): the yield compounds annually over business days / 252, the
//! half-year coupon is the geometric half of the annual rate, the quotation is
//! truncated to four decimals and the PU to six.
//!
//! What it shows:
//!   1. which index level each market reads at settlement;
//!   2. a UK gilt: money yield, money price and accrued, and the yield back;
//!   3. an Australian bond: Kt, the price from a real yield, and back;
//!   4. a Brazilian NTN-B: the VNA, the price on business/252, and back;
//!   5. one real yield, three prices: what each convention changes.
//!
//! Limitations: the rounding makes the Australian and Brazilian prices step
//! functions of the yield, so a yield solved from a price lands on the step
//! and the round trip is exact on the price, not on the yield. Kt here is the
//! ratio form read from the index curve; a desk passes the published factor
//! instead.
//!
//! Market: only the valuation date comes from the shared market in
//! `src/lib.rs`. The three bonds, the UK-RPI, AU-CPI and BR-IPCA index levels
//! and the flat discount curves are made-up data for illustration, not a
//! market record.
//!
//! Run:  cargo run -p helixio-examples --example bonds-linker_street_conventions

use helixrs::Result;
use jiff::civil::{Date, date};
use std::sync::Arc;

use helixio_examples::MARKET_DATE;
use helixrs::marketdata::fixings::FixingsView;
use helixrs::{
    AnyInstrument, Calendar, CollateralSpec, Currency, Curve, DayCountFraction, FixingKey,
    FixingStore, Frequency, Inflation, InflationCurve, InflationLinkedBond, LevelInterpolation,
    LinkerConvention, MarketContext, MonthObservation, PiecewiseInflation, PriceBasis,
    PricingRiskFactors, anbima_nominal_value, anbima_price_from_real_yield,
    anbima_real_yield_from_price, australian_coupon_factor, australian_indexation_factor,
    australian_price_from_real_yield, australian_real_yield_from_price, calendar,
    real_price_from_real_yield, reference_index, street_index_ratio, uk_money_accrued,
    uk_money_dirty_price_from_real_yield, uk_money_yield_from_real_yield,
    uk_real_yield_from_money_dirty_price, uk_real_yield_from_money_yield,
};

// Made-up data for illustration, not a market record: synthetic index levels.
// Each list is the prints up to the close, then one far projected level. RPI is
// monthly, the Australian CPI quarterly (keyed on the quarter's last month) and
// IPCA is keyed on the 15th, the day the VNA steps to a new print.
const AU_CPI: &[(Date, f64)] = &[
    (date(2025, 12, 1), 141.0),
    (date(2026, 3, 1), 142.1),
    (date(2026, 6, 1), 143.0),
    (date(2026, 9, 1), 144.2),
    (date(2036, 9, 1), 190.0),
];
const BR_IPCA: &[(Date, f64)] = &[
    (date(2026, 9, 15), 7300.0),
    (date(2026, 10, 15), 7330.0),
    (date(2026, 11, 15), 7362.0),
    (date(2036, 11, 15), 12000.0),
];
// Made-up data for illustration, not a market record: four fictional bonds
// with one real coupon and one set of dates, so only the convention differs.
const ISSUE: Date = date(2024, 8, 15);
const MATURITY: Date = date(2034, 8, 15);
const REAL_COUPON: f64 = 0.03;
const REAL_YIELD: f64 = 0.02;
const BASE_OLD_GILT: f64 = 385.0;
const BASE_NEW_GILT: f64 = 392.0;
const BASE_AUD: f64 = 137.0;
const BASE_NTNB: f64 = 1600.0;

fn uk_rpi() -> Vec<(Date, f64)> {
    let mut levels: Vec<(Date, f64)> = (1..10_i8)
        .map(|m| (date(2026, m, 1), 400.0 + 1.2 * f64::from(m)))
        .collect();
    levels.push((date(2036, 9, 1), 560.0));
    levels
}

/// An index, the currency its bonds pay in, and its levels.
type Series = (&'static str, &'static str, Vec<(Date, f64)>);

/// The four bonds and the market they are quoted on.
struct Desk {
    market: MarketContext,
    old_gilt: InflationLinkedBond,
    new_gilt: InflationLinkedBond,
    aud: InflationLinkedBond,
    ntnb: InflationLinkedBond,
}

const UK: LinkerConvention = LinkerConvention::UkDmo;
const AU: LinkerConvention = LinkerConvention::AustralianKt;
const BR: LinkerConvention = LinkerConvention::AnbimaBus252;

/// A level of a made-up series, by its date.
fn level(levels: &[(Date, f64)], at: Date) -> f64 {
    levels.iter().find(|(d, _)| *d == at).expect("a level").1
}

fn linker(
    currency: &str,
    index: &str,
    base: f64,
    lag_months: u32,
    frequency: Frequency,
) -> Result<InflationLinkedBond> {
    Ok(InflationLinkedBond::new(
        Currency::new(currency)?,
        index,
        base,
        REAL_COUPON,
        lag_months,
        frequency,
        DayCountFraction::ActActIcma,
        100.0,
        ISSUE,
        MATURITY,
    )?)
}

fn inflation_curve(levels: &[(Date, f64)]) -> Result<Inflation> {
    let nodes: Vec<_> = levels.iter().map(|(d, l)| (*d, *l)).collect();
    Ok(Inflation::Piecewise(PiecewiseInflation::new(
        MARKET_DATE,
        &nodes,
        LevelInterpolation::Linear,
        DayCountFraction::Act365Fixed,
    )?))
}

/// A street quote reads the index only; a flat 4% curve per currency is there
/// because the market must be able to resolve everything the bond declares.
fn market_on(series: &[Series]) -> Result<MarketContext> {
    let today = MARKET_DATE;
    let mut market = MarketContext::new(today);
    let mut prints = Vec::new();
    for (index, currency, levels) in series {
        market = market
            .with_discount(
                CollateralSpec::from(currency.parse::<Currency>()?),
                Curve::flat(today, 0.04, DayCountFraction::Act365Fixed)?,
            )
            .with_inflation_curve(*index, inflation_curve(levels)?);
        for (at, level) in levels.iter().filter(|(at, _)| *at <= today) {
            // The name the curve is pinned under, drawn from no registry.
            prints.push((FixingKey::Resolved((*index).to_string()), *at, *level));
        }
    }
    Ok(market.with_fixings(FixingStore::from_observations_checked(&prints)?))
}

/// Runs a street rule on the prints and the index curve `bond` resolves.
fn read<T>(
    bond: &InflationLinkedBond,
    market: &MarketContext,
    rule: impl FnOnce(&FixingsView<'_, f64>, &dyn InflationCurve<f64>) -> Result<T>,
) -> Result<T> {
    let lifted = market.lift::<f64>();
    let view = market.view(&lifted)?;
    let resolved = view.resolve(&bond.risk_factors()?)?;
    let curve = resolved.inflation.as_ref().expect("the index curve");
    rule(&resolved.fixings, curve)
}

fn floor_dp(x: f64, scale: f64) -> f64 {
    (x * scale).floor() / scale
}

// --- 1. Which index level each market reads --------------------------------
// Settling on 2 November, an old gilt reads March RPI, eight months back and
// flat all month. A new gilt reads three months back and moves daily from the
// August print towards September's. The Australian bond reads six months back,
// and the NTN-B reads IPCA as of the settlement day itself, with no lag.
fn index_read(desk: &Desk) -> Result<(f64, f64, f64)> {
    let (today, rpi) = (MARKET_DATE, uk_rpi());
    let Desk {
        market,
        old_gilt,
        new_gilt,
        ..
    } = desk;
    let flat_on = |at| {
        read(old_gilt, market, |f, c| {
            Ok(reference_index(old_gilt, at, MonthObservation::Flat, f, c)?)
        })
    };
    let flat = flat_on(today)?;
    let daily = read(new_gilt, market, |f, c| {
        let daily = MonthObservation::DailyInterpolated;
        Ok(reference_index(new_gilt, today, daily, f, c)?)
    })?;
    let (aug, sep) = (level(&rpi, date(2026, 8, 1)), level(&rpi, date(2026, 9, 1)));
    let cpi_read = inflation_curve(AU_CPI)?
        .view::<f64>()
        .index_level(date(2026, 5, 2))?;
    let ipca_read = inflation_curve(BR_IPCA)?.view::<f64>().index_level(today)?;
    println!(
        "RPI flat 8m {flat:.4}, RPI daily 3m {daily:.4}, CPI 6m {cpi_read:.4}, IPCA today {ipca_read:.4}"
    );
    assert!((flat - level(&rpi, date(2026, 3, 1))).abs() < 1e-15);
    assert!((daily - (aug + (sep - aug) * f64::from(today.day() - 1) / 30.0)).abs() < 1e-12);
    assert!(
        (flat_on(date(2026, 11, 30))? - flat).abs() < 1e-15,
        "flat all month"
    );
    Ok((daily, cpi_read, ipca_read))
}

// --- 2. A UK gilt: money yield and money price ------------------------------
// The DMO turns a real yield into a money yield by assuming 3% inflation:
// (1 + money/2) = (1 + real/2) x 1.03^0.5. The old gilt's money price projects
// its unknown dividends at that rate; the new gilt needs no assumption, its
// money price is the real dirty price times the rounded index ratio. Either
// price gives the real yield back.
fn uk_gilt(desk: &Desk, daily: f64) -> Result<f64> {
    let today = MARKET_DATE;
    let Desk {
        market,
        old_gilt,
        new_gilt,
        ..
    } = desk;
    let money_yield = uk_money_yield_from_real_yield(REAL_YIELD, 0.03);
    println!(
        "real {:.4}% is money {:.6}%",
        REAL_YIELD * 100.0,
        money_yield * 100.0
    );
    assert!(((1.0 + money_yield / 2.0) - (1.0 + REAL_YIELD / 2.0) * 1.03_f64.sqrt()).abs() < 1e-15);
    assert!((uk_real_yield_from_money_yield(money_yield, 0.03) - REAL_YIELD).abs() < 1e-15);
    let mut money = 0.0;
    for (name, gilt) in [("old gilt", old_gilt), ("new gilt", new_gilt)] {
        let (dirty, accrued, back) = read(gilt, market, |f, c| {
            let dirty =
                uk_money_dirty_price_from_real_yield(gilt, UK, REAL_YIELD, today, f, c, None)?;
            let accrued = uk_money_accrued(gilt, UK, today, f, c, None)?;
            let back = uk_real_yield_from_money_dirty_price(gilt, UK, dirty, today, f, c, None)?;
            Ok((dirty, accrued, back))
        })?;
        println!(
            "{name}: money dirty {dirty:.6}, accrued {accrued:.6}, yield back {:.6}%",
            back * 100.0
        );
        assert!((back - REAL_YIELD).abs() < 1e-9 && 0.0 < accrued && accrued < dirty);
        money = dirty;
    }
    let uk_ratio = read(new_gilt, market, |f, c| {
        Ok(street_index_ratio(new_gilt, UK, today, f, c)?)
    })?;
    let uk_real: f64 =
        real_price_from_real_yield(new_gilt, UK, REAL_YIELD, today, PriceBasis::Dirty)?;
    let rounded = ((daily * 1e5).round() / 1e5 / BASE_NEW_GILT * 1e5).round() / 1e5;
    assert!((uk_ratio - rounded).abs() < 1e-12);
    assert!(
        (money - uk_real * uk_ratio).abs() < 1e-12,
        "new gilt: real dirty times the ratio"
    );
    Ok(uk_real)
}

// --- 3. An Australian capital-indexed bond ----------------------------------
// Kt is the indexed capital per 100 face, to two decimals. p is half the CPI
// growth over the two quarters that end two quarters before the next coupon,
// the rate Kt steps by. With i = yield/4, v = 1/(1+i), n coupons after the
// next and f of d days left in the quarter, the AOFM price is
// v^(f/d) x (g(1 + a_n) + 100 v^n) x Kt (1 + p/100)^(-f/d) / 100, to 3 decimals.
fn australian_bond(desk: &Desk, cpi_read: f64) -> Result<(f64, f64)> {
    let today = MARKET_DATE;
    let Desk { market, aud, .. } = desk;
    let next_coupon = date(2026, 11, 15);
    let (kt, p, au_price, au_back, au_again) = read(aud, market, |f, c| {
        let kt = australian_indexation_factor(aud, AU, today, f, c)?;
        let p = australian_coupon_factor(aud, next_coupon, f, c)?;
        let price = australian_price_from_real_yield(aud, AU, REAL_YIELD, today, kt, f, c)?;
        let back = australian_real_yield_from_price(aud, AU, price, today, kt, f, c)?;
        let again = australian_price_from_real_yield(aud, AU, back, today, kt, f, c)?;
        Ok((kt, p, price, back, again))
    })?;
    println!(
        "Kt {kt:.2}, p {p:.2}, price {au_price:.3}, yield back {:.4}%",
        au_back * 100.0
    );
    assert!((kt - (100.0 * cpi_read / BASE_AUD * 100.0).round() / 100.0).abs() < 1e-9);
    let growth = level(AU_CPI, date(2026, 6, 1)) / level(AU_CPI, date(2025, 12, 1)) - 1.0;
    assert!((p - (50.0 * growth * 100.0).round() / 100.0).abs() < 1e-12);
    let (i, n, g) = (REAL_YIELD / 4.0, 31, 100.0 * REAL_COUPON / 4.0);
    let v = 1.0 / (1.0 + i);
    let left = f64::from((next_coupon - today).get_days())
        / f64::from((next_coupon - date(2026, 8, 15)).get_days());
    let au_capital = kt * (1.0 + p / 100.0).powf(-left);
    let by_hand =
        v.powf(left) * (g * (1.0 + (1.0 - v.powi(n)) / i) + 100.0 * v.powi(n)) * au_capital / 100.0;
    assert!((au_price - (by_hand * 1e3).round() / 1e3).abs() < 1e-9);
    assert!((au_again - au_price).abs() < 1e-15);
    Ok((au_price, au_capital))
}

// --- 4. A Brazilian NTN-B ------------------------------------------------------
// The VNA is 1000 at the base date grown by IPCA, truncated to six decimals.
// Each flow (the geometric half-year coupon, plus 100 at maturity) is
// discounted at (1 + yield)^(du/252), du the Sao Paulo business days from
// settlement to payment. Their sum, truncated to four decimals, is the
// quotation; the PU is VNA x quotation / 100, truncated to six. 2 November is
// a holiday in Brazil, so du counts from the next business day.
fn ntn_b(desk: &Desk, ipca_read: f64) -> Result<f64> {
    let today = MARKET_DATE;
    let Desk { market, ntnb, .. } = desk;
    let sao_paulo: Arc<dyn Calendar> = calendar("BRSP")?;
    let vna = read(ntnb, market, |f, c| {
        Ok(anbima_nominal_value(ntnb, BR, today, f, c)?)
    })?;
    let quote = anbima_price_from_real_yield(ntnb, BR, REAL_YIELD, today, vna, sao_paulo.as_ref())?;
    let first = quote.parcels[0];
    println!(
        "VNA {vna:.6}, quotation {:.4}, PU {:.6}",
        quote.cotacao, quote.price
    );
    println!(
        "{} parcels, the first on {} after {} business days: {:.10}",
        quote.parcels.len(),
        first.date,
        first.du,
        first.pv
    );
    let coupon = ((1.03_f64.sqrt() - 1.0) * 100.0 * 1e6).round() / 1e6;
    let summed: f64 = quote.parcels.iter().map(|parcel| parcel.pv).sum();
    assert!(!sao_paulo.is_business_day(today));
    assert_eq!(first.du, sao_paulo.business_days_between(today, first.date));
    assert!((vna - floor_dp(1000.0 * ipca_read / BASE_NTNB, 1e6)).abs() < 1e-9);
    let years = f64::from(i32::try_from(first.du).expect("a count of days")) / 252.0;
    assert!((first.pv - coupon / (1.0 + REAL_YIELD).powf(years)).abs() < 1e-9);
    assert!((quote.cotacao - floor_dp(summed, 1e4)).abs() < 1e-9);
    assert!((quote.price - floor_dp(vna * quote.cotacao / 100.0, 1e6)).abs() < 1e-6);
    let br_back =
        anbima_real_yield_from_price(ntnb, BR, quote.price, today, vna, sao_paulo.as_ref())?;
    println!("yield back {:.4}%", br_back * 100.0);
    let again = anbima_price_from_real_yield(ntnb, BR, br_back, today, vna, sao_paulo.as_ref())?;
    assert!((again.price - quote.price).abs() < 1e-15);
    Ok(quote.cotacao)
}

// --- 5. One real yield, three prices -----------------------------------------
// Strip the indexation and the three markets still disagree about what a 3%
// coupon at a 2% real yield costs. The 2% compounds twice a year in London,
// four times in Sydney and once in Sao Paulo; the Brazilian coupon is the
// geometric half, not half; and Brazil counts business days where the others
// count calendar days. A real yield only compares within its own convention.
fn three_prices(uk_real: f64, (au_price, au_capital): (f64, f64), cotacao: f64) {
    let au_real = 100.0 * au_price / au_capital;
    let annual = [2, 4, 1].map(|k| (1.0 + REAL_YIELD / f64::from(k)).powi(k) - 1.0);
    println!(
        "per 100 indexed at {:.2}%: UK {uk_real:.4}, Australia {au_real:.4}, Brazil {:.4}",
        REAL_YIELD * 100.0,
        cotacao
    );
    println!(
        "annual equivalents: UK {:.4}%, Australia {:.4}%, Brazil {:.4}%",
        annual[0] * 100.0,
        annual[1] * 100.0,
        annual[2] * 100.0
    );
    let gaps = [uk_real - au_real, au_real - cotacao, uk_real - cotacao];
    assert!(gaps.iter().all(|gap| gap.abs() > 0.01));
    assert!(
        annual[1] > annual[0] && annual[0] > annual[2],
        "the same quoted yield, three effective yields"
    );
}

fn main() -> Result<()> {
    let desk = Desk {
        market: market_on(&[
            ("UK-RPI", "GBP", uk_rpi()),
            ("AU-CPI", "AUD", AU_CPI.to_vec()),
            ("BR-IPCA", "BRL", BR_IPCA.to_vec()),
        ])?,
        old_gilt: linker("GBP", "UK-RPI", BASE_OLD_GILT, 8, Frequency::SemiAnnual)?,
        new_gilt: linker("GBP", "UK-RPI", BASE_NEW_GILT, 3, Frequency::SemiAnnual)?,
        aud: linker("AUD", "AU-CPI", BASE_AUD, 6, Frequency::Quarterly)?,
        ntnb: linker("BRL", "BR-IPCA", BASE_NTNB, 0, Frequency::SemiAnnual)?,
    };
    println!(
        "product              {}",
        AnyInstrument::from(desk.ntnb.clone()).product_name()
    );
    let (daily, cpi_read, ipca_read) = index_read(&desk)?;
    let uk_real = uk_gilt(&desk, daily)?;
    let australian = australian_bond(&desk, cpi_read)?;
    let cotacao = ntn_b(&desk, ipca_read)?;
    three_prices(uk_real, australian, cotacao);
    Ok(())
}
